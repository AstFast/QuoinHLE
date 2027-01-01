use super::*;

const STEPS: u32 = 0x1070f53;
const RUNTIME: u32 = 0x1070f54;
const STEPTIME: u32 = 0x1070f55;
const MODE: u32 = 0x1070f56;
const STEP_SIGNAL: u32 = 0x1070f57;
const START_SIGNAL: u32 = 0x1070f58;
const END_SIGNAL: u32 = 0x1070f59;
const CURRENT_STEP: u32 = 0x1070f5a;
const CURRENT_TIME: u32 = 0x1070f5b;
const END_ACTION: u32 = 0x1070f5c;
const DESCRIPTOR: u32 = 0x1070f5d;
const WIDGET: u32 = 0x1015952;
const CONTAINER: u32 = 0x1015932;
const BITMAP: u32 = 0x1054a86;
const TWEEN: u32 = 0x10ac7eb;
const INTERFERENCE_ACTION: u32 = 0x10afa71;
const INTERFERENCE_SIGNAL: u32 = 0x10afa72;

pub(super) struct Transition {
    properties: HashMap<u32, Vec<i32>>,
    objects: HashMap<u32, u32>,
    started: bool,
    ended: bool,
    previous: Vec<i32>,
    observed: Vec<i32>,
}

impl Default for Transition {
    fn default() -> Self {
        Self {
            properties: HashMap::from([
                (STEPS, vec![100]),
                (RUNTIME, vec![3000]),
                (STEPTIME, vec![30]),
                (MODE, vec![0]),
                (CURRENT_STEP, vec![0]),
                (CURRENT_TIME, vec![0]),
                (END_ACTION, vec![0]),
                (INTERFERENCE_ACTION, vec![0]),
                (DESCRIPTOR, Vec::new()),
                (STEP_SIGNAL, vec![1]),
                (START_SIGNAL, vec![1]),
                (END_SIGNAL, vec![1]),
                (INTERFERENCE_SIGNAL, vec![1]),
            ]),
            objects: HashMap::new(),
            started: false,
            ended: false,
            previous: Vec::new(),
            observed: Vec::new(),
        }
    }
}

fn object_property(prop: u32) -> bool {
    matches!(
        prop,
        WIDGET
            | CONTAINER
            | BITMAP
            | TWEEN
            | STEP_SIGNAL
            | START_SIGNAL
            | END_SIGNAL
            | INTERFERENCE_SIGNAL
    )
}
fn signal_property(prop: u32) -> bool {
    matches!(
        prop,
        STEP_SIGNAL | START_SIGNAL | END_SIGNAL | INTERFERENCE_SIGNAL
    )
}

impl Runtime {
    pub(super) fn mp_tween(&mut self, owner: u32, slot: u32) -> Result<u32, Error> {
        debug_assert_eq!(slot, 3);
        let [current, total, range, out] = self.args()?;
        if out == 0 || total as i32 <= 0 || (current as i32) < 0 || current > total {
            return Ok(g::AEE_EBADPARM);
        }
        let t = (current as i32).clamp(0, total as i32) as f64 / total as f64;
        let bounce = |mut t: f64| -> f64 {
            if t < 1.0 / 2.75 {
                7.5625 * t * t
            } else if t < 2.0 / 2.75 {
                t -= 1.5 / 2.75;
                7.5625 * t * t + 0.75
            } else if t < 2.5 / 2.75 {
                t -= 2.25 / 2.75;
                7.5625 * t * t + 0.9375
            } else {
                t -= 2.625 / 2.75;
                7.5625 * t * t + 0.984375
            }
        };
        let value = match self.mp.instances[&owner].class {
            0x010ac7e5 => t * t,
            0x010ac7e6 => 1.0 - (1.0 - t) * (1.0 - t),
            0x010ac7e7 => {
                if t < 0.5 {
                    2.0 * t * t
                } else {
                    1.0 - 2.0 * (1.0 - t) * (1.0 - t)
                }
            }
            0x010ac7e8 => 1.0 - bounce(1.0 - t),
            0x010ac7e9 => bounce(t),
            0x010ac7ea => {
                if t < 0.5 {
                    (1.0 - bounce(1.0 - 2.0 * t)) / 2.0
                } else {
                    (1.0 + bounce(2.0 * t - 1.0)) / 2.0
                }
            }
            _ => return Ok(g::AEE_ECLASSNOTSUPPORT),
        };
        self.cpu.mem.write_u32(
            out,
            (value * range as i32 as f64)
                .round()
                .clamp(i32::MIN as f64, i32::MAX as f64) as i32 as u32,
        )?;
        Ok(0)
    }
    pub(super) fn mp_drop_transition(&mut self, owner: u32) -> Result<(), Error> {
        if let Some(t) = self.mp.transitions.remove(&owner) {
            let class = self.mp.instances[&owner].class;
            for (prop, object) in t.objects {
                if object != 0 && !(class == 0x01071964 && prop == WIDGET) {
                    self.mp_invoke(object, 1, &[])?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn mp_transition(&mut self, owner: u32, slot: u32) -> Result<u32, Error> {
        match slot {
            3 => {
                let [prop, ptr, count, object] = self.args()?;
                let class = self.mp.instances[&owner].class;
                if prop == BITMAP || prop == CONTAINER && class != 0x0106f265 {
                    return Ok(g::AEE_EBADPARM);
                }
                if class == 0x01071964 && prop == TWEEN && object != 0 {
                    // The supplied headers omit the IDs for the optional
                    // scroller velocity/acceleration parameter protocol.
                    // Plain tweens work; parameterized ones cannot be configured.
                    let parameterized = self.mp_temp(4, |rt, p| {
                        let result = rt.mp_invoke(object, 2, &[0x0104047f, p])?;
                        if result != 0 {
                            return Ok(false);
                        }
                        let face = rt.cpu.mem.read_u32(p)?;
                        if face != 0 {
                            rt.mp_invoke(face, 1, &[])?;
                        }
                        Ok(face != 0)
                    })?;
                    if parameterized {
                        return Ok(g::AEE_EUNSUPPORTED);
                    }
                }
                if object_property(prop) {
                    if count > if signal_property(prop) { 1 } else { 0 } || count != 0 && ptr == 0 {
                        return Ok(g::AEE_EBADPARM);
                    }
                    let state = if count == 1 {
                        self.cpu.mem.read_u32(ptr)?
                    } else {
                        1
                    };
                    if state > 1 {
                        return Ok(g::AEE_EBADPARM);
                    }
                    let weak = prop == WIDGET && class == 0x01071964;
                    if object != 0 && !weak {
                        self.mp_invoke(object, 0, &[])?;
                    }
                    let old = self
                        .mp
                        .transitions
                        .get_mut(&owner)
                        .unwrap()
                        .objects
                        .insert(prop, object)
                        .unwrap_or(0);
                    if signal_property(prop) {
                        self.mp
                            .transitions
                            .get_mut(&owner)
                            .unwrap()
                            .properties
                            .insert(prop, vec![state as i32]);
                    }
                    if old != 0 && !weak {
                        self.mp_invoke(old, 1, &[])?;
                    }
                    return Ok(0);
                }
                if object != 0
                    || ptr == 0
                    || !self.mp.transitions[&owner].properties.contains_key(&prop)
                {
                    return Ok(g::AEE_EBADPARM);
                }
                let needed = if prop == DESCRIPTOR {
                    match class {
                        0x0106f266 => 2,
                        0x01071964 => 3,
                        _ => 4,
                    }
                } else {
                    1
                };
                if count != needed {
                    return Ok(g::AEE_EBADPARM);
                }
                let mut values = Vec::new();
                for i in 0..count {
                    values.push(self.cpu.mem.read_u32(ptr + i * 4)? as i32);
                }
                let valid = match prop {
                    STEPS => values[0] > 0,
                    RUNTIME => values[0] >= 0,
                    STEPTIME => values[0] > 0,
                    CURRENT_STEP | CURRENT_TIME => values[0] >= 0,
                    MODE | END_ACTION => matches!(values[0], 0 | 1),
                    INTERFERENCE_ACTION => (0..=2).contains(&values[0]),
                    DESCRIPTOR => match class {
                        0x0106f266 => values.iter().all(|v| (0..=255).contains(v)),
                        0x0106f9ec | 0x010734f1 => values.iter().all(|v| *v >= 0),
                        0x01071964 => (1..=4).contains(&values[2]),
                        _ => true,
                    },
                    _ => false,
                };
                if !valid {
                    return Ok(g::AEE_EBADPARM);
                }
                self.mp
                    .transitions
                    .get_mut(&owner)
                    .unwrap()
                    .properties
                    .insert(prop, values);
                Ok(0)
            }
            4 => {
                let [prop, ptr, capacity, required, out] = self.args()?;
                if (capacity as i32) < 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                let t = &self.mp.transitions[&owner];
                let class = self.mp.instances[&owner].class;
                if prop == BITMAP || prop == CONTAINER && class != 0x0106f265 {
                    return Ok(g::AEE_EBADPARM);
                }
                if !t.properties.contains_key(&prop) && !object_property(prop) {
                    return Ok(g::AEE_EBADPARM);
                }
                let values = t.properties.get(&prop).cloned().unwrap_or_default();
                let object = t.objects.get(&prop).copied().unwrap_or(0);
                if required != 0 {
                    self.cpu.mem.write_u32(required, values.len() as u32)?;
                }
                if out != 0 {
                    self.cpu.mem.write_u32(out, 0)?;
                }
                if ptr != 0 && (capacity as usize) < values.len() {
                    return Ok(g::AEE_EBUFFERTOOSMALL);
                }
                if ptr != 0 {
                    for (i, value) in values.iter().enumerate() {
                        self.cpu.mem.write_u32(ptr + i as u32 * 4, *value as u32)?;
                    }
                }
                if out != 0 && object != 0 {
                    self.mp_invoke(object, 0, &[])?;
                    self.cpu.mem.write_u32(out, object)?;
                }
                Ok(0)
            }
            5 => {
                let [offset, status] = self.args()?;
                if status == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                self.mp_transition_step(owner, offset as i32, status)
            }
            6 => {
                let t = self.mp.transitions.get_mut(&owner).unwrap();
                t.started = false;
                t.ended = false;
                t.previous.clear();
                t.observed.clear();
                t.properties.insert(CURRENT_STEP, vec![0]);
                t.properties.insert(CURRENT_TIME, vec![0]);
                Ok(0)
            }
            _ => unreachable!(),
        }
    }

    fn mp_transition_signal(&mut self, owner: u32, prop: u32) -> Result<(), Error> {
        if let Some(t) = self.mp.transitions.get(&owner) {
            if t.properties[&prop][0] != 0 {
                let signal = t.objects.get(&prop).copied().unwrap_or(0);
                if signal != 0 {
                    self.mp_invoke(signal, 3, &[])?;
                }
            }
        }
        Ok(())
    }

    fn mp_transition_snapshot(&mut self, owner: u32) -> Result<Result<Vec<i32>, u32>, Error> {
        let t = &self.mp.transitions[&owner];
        let class = self.mp.instances[&owner].class;
        let widget = t.objects.get(&WIDGET).copied().unwrap_or(0);
        let container = t.objects.get(&CONTAINER).copied().unwrap_or(0);
        let direction = t.properties[&DESCRIPTOR].get(2).copied().unwrap_or(0);
        self.mp_temp(32, |rt, p| {
            match class {
                0x0106f9ec => {
                    rt.mp_invoke(widget, 6, &[p])?;
                }
                0x0106f265 => {
                    let held = if container == 0 {
                        rt.mp_invoke(widget, 8, &[p + 20])?;
                        rt.cpu.mem.read_u32(p + 20)?
                    } else {
                        0
                    };
                    let parent = if container != 0 { container } else { held };
                    let answer = (|| -> Result<Result<Vec<i32>, u32>, Error> {
                        if parent == 0 {
                            return Ok(Err(g::AEE_EBADSTATE));
                        }
                        let err = rt.mp_invoke(parent, 2, &[m::IID_XY, p + 24])?;
                        if err != 0 {
                            return Ok(Err(err));
                        }
                        let xy = rt.cpu.mem.read_u32(p + 24)?;
                        let result = rt.mp_invoke(xy, 9, &[widget, p]);
                        let release = rt.mp_invoke(xy, 1, &[]);
                        let err = result?;
                        release?;
                        if err != 0 {
                            return Ok(Err(err));
                        }
                        Ok(Ok(vec![
                            rt.cpu.mem.read_u32(p)? as i32,
                            rt.cpu.mem.read_u32(p + 4)? as i32,
                        ]))
                    })();
                    let release = if held != 0 {
                        rt.mp_invoke(held, 1, &[])
                    } else {
                        Ok(0)
                    };
                    let answer = answer?;
                    release?;
                    return Ok(answer);
                }
                0x0106f266 | 0x01071964 => {
                    let prop = if class == 0x0106f266 {
                        0x157
                    } else if direction <= 2 {
                        0x155
                    } else {
                        0x154
                    };
                    if rt.mp_invoke(widget, 3, &[0x800, prop, p])? == 0 {
                        return Ok(Err(g::AEE_EUNSUPPORTED));
                    }
                    return Ok(Ok(vec![rt.cpu.mem.read_u32(p)? as i32]));
                }
                0x010734f1 => {
                    rt.cpu.mem.write_u32(p + 12, 0x010962bd)?;
                    rt.cpu.mem.write_u32(p + 16, 8)?;
                    rt.cpu.mem.write_u32(p + 20, p)?;
                    if rt.mp_invoke(widget, 3, &[0x800, 0x600, p + 12])? == 0 {
                        return Ok(Err(g::AEE_EUNSUPPORTED));
                    }
                }
                _ => return Ok(Err(g::AEE_ECLASSNOTSUPPORT)),
            }
            Ok(Ok(vec![
                rt.cpu.mem.read_u32(p)? as i32,
                rt.cpu.mem.read_u32(p + 4)? as i32,
            ]))
        })
    }

    fn mp_transition_step(&mut self, owner: u32, offset: i32, status: u32) -> Result<u32, Error> {
        let t = &self.mp.transitions[&owner];
        let class = self.mp.instances[&owner].class;
        let (steps, runtime, frame, repeat) = (
            t.properties[&STEPS][0],
            t.properties[&RUNTIME][0],
            t.properties[&MODE][0] != 0,
            t.properties[&END_ACTION][0] != 0,
        );
        if !frame && offset < 0 {
            return Ok(g::AEE_EBADPARM);
        }
        if t.ended && !repeat {
            self.cpu.mem.write_u32(status, 1)?;
            return Ok(0);
        }
        let widget = t.objects.get(&WIDGET).copied().unwrap_or(0);
        let desc = t.properties[&DESCRIPTOR].clone();
        if widget == 0 || desc.is_empty() {
            return Ok(g::AEE_EBADSTATE);
        }
        let old_step = t.properties[&CURRENT_STEP][0];
        let mut step = if frame {
            old_step.saturating_add(1)
        } else if runtime == 0 {
            steps
        } else {
            ((offset as i64 * steps as i64) / runtime as i64).min(steps as i64) as i32
        };
        if repeat && frame && step > steps {
            step = 1;
        }
        let time = if frame {
            ((runtime as i64 * step as i64) / steps as i64) as i32
        } else if repeat && runtime > 0 && offset > runtime {
            offset % runtime
        } else {
            offset.min(runtime)
        };
        if !frame && repeat && runtime > 0 {
            step = ((time as i64 * steps as i64) / runtime as i64) as i32;
        }
        let first = !t.started;
        let old_ended = t.ended;
        let previous = t.previous.clone();
        let observed = t.observed.clone();
        let interference = t.properties[&INTERFERENCE_ACTION][0];
        let tween = t.objects.get(&TWEEN).copied().unwrap_or(0);
        let container = t.objects.get(&CONTAINER).copied().unwrap_or(0);
        let total = if frame { steps } else { runtime.max(1) };
        let current = if frame {
            step.min(steps)
        } else if runtime == 0 {
            total
        } else {
            time
        };
        if interference != 0 && !observed.is_empty() {
            let actual = match self.mp_transition_snapshot(owner)? {
                Ok(values) => values,
                Err(err) => return Ok(err),
            };
            if actual != observed {
                self.mp_transition_signal(owner, INTERFERENCE_SIGNAL)?;
                if interference == 2 {
                    self.mp.transitions.get_mut(&owner).unwrap().ended = true;
                    self.cpu.mem.write_u32(status, 1)?;
                    self.mp_transition_signal(owner, END_SIGNAL)?;
                    return Ok(0);
                }
            }
        }
        let mut values = Vec::new();
        let mut scroller_done = false;
        if class != 0x01071964 {
            let n = desc.len() / 2;
            for i in 0..n {
                let range = desc[i + n] as i64 - desc[i] as i64;
                let delta = if tween == 0 {
                    range * current as i64 / total as i64
                } else {
                    let Ok(range) = i32::try_from(range) else {
                        return Ok(g::AEE_EBADPARM);
                    };
                    let result = self.mp_temp(4, |rt, p| {
                        let err = rt.mp_invoke(
                            tween,
                            3,
                            &[current as u32, total as u32, range as u32, p],
                        )?;
                        if err != 0 {
                            return Ok(Err(err));
                        }
                        Ok(Ok(rt.cpu.mem.read_u32(p)? as i32))
                    })?;
                    match result {
                        Ok(value) => value as i64,
                        Err(e) => return Ok(e),
                    }
                };
                let Ok(value) = i32::try_from(desc[i] as i64 + delta) else {
                    return Ok(g::AEE_EBADPARM);
                };
                values.push(value);
            }
        } else {
            let ticks = if frame {
                step
            } else {
                time / self.mp.transitions[&owner].properties[&STEPTIME][0]
            };
            let limit = if frame {
                steps
            } else {
                runtime / self.mp.transitions[&owner].properties[&STEPTIME][0]
            };
            let velocity = desc[0] as i128;
            let acceleration = desc[1] as i128;
            let braking =
                velocity != 0 && acceleration != 0 && velocity.signum() != acceleration.signum();
            let stop = if velocity == 0 {
                0
            } else if braking {
                ((velocity.abs() + acceleration.abs() - 1) / acceleration.abs()).min(limit as i128)
                    as i32
            } else {
                limit
            };
            let ticks = ticks.min(stop);
            scroller_done = ticks >= stop;
            // Clamp at the zero-velocity instant, including a fractional final
            // tick, so a delayed Step can never scroll backwards while braking.
            let distance_at = |ticks: i32| {
                if braking && acceleration.abs() * ticks as i128 >= velocity.abs() {
                    velocity.signum() * velocity * velocity / (2 * acceleration.abs())
                } else {
                    velocity * ticks as i128 + acceleration * ticks as i128 * ticks as i128 / 2
                }
            };
            let distance = if tween == 0 || stop == 0 {
                distance_at(ticks).clamp(i32::MIN as i128, i32::MAX as i128) as i32
            } else {
                let Ok(range) = i32::try_from(distance_at(stop)) else {
                    return Ok(g::AEE_EBADPARM);
                };
                let result = self.mp_temp(4, |rt, p| {
                    let err =
                        rt.mp_invoke(tween, 3, &[ticks as u32, stop as u32, range as u32, p])?;
                    if err != 0 {
                        return Ok(Err(err));
                    }
                    Ok(Ok(rt.cpu.mem.read_u32(p)? as i32))
                })?;
                match result {
                    Ok(value) => value,
                    Err(err) => return Ok(err),
                }
            };
            values.push(distance);
        }
        let result = self.mp_temp(32, |rt, p| {
            match class {
                0x0106f9ec => {
                    rt.cpu.mem.write_u32(p, values[0] as u32)?;
                    rt.cpu.mem.write_u32(p + 4, values[1] as u32)?;
                    rt.mp_invoke(widget, 7, &[p])?;
                }
                0x0106f265 => {
                    rt.mp_invoke(widget, 8, &[p + 20])?;
                    let parent = if container != 0 {
                        container
                    } else {
                        rt.cpu.mem.read_u32(p + 20)?
                    };
                    let held = rt.cpu.mem.read_u32(p + 20)?;
                    let answer = (|| -> Result<u32, Error> {
                        if parent == 0 {
                            return Ok(g::AEE_EBADSTATE);
                        }
                        let err = rt.mp_invoke(parent, 2, &[m::IID_XY, p + 24])?;
                        if err != 0 {
                            return Ok(err);
                        }
                        let xy = rt.cpu.mem.read_u32(p + 24)?;
                        let result = (|| -> Result<u32, Error> {
                            let err = rt.mp_invoke(xy, 9, &[widget, p])?;
                            if err != 0 {
                                return Ok(err);
                            }
                            rt.cpu.mem.write_u32(p, values[0] as u32)?;
                            rt.cpu.mem.write_u32(p + 4, values[1] as u32)?;
                            rt.mp_invoke(xy, 8, &[widget, 0, p])
                        })();
                        let release = rt.mp_invoke(xy, 1, &[]);
                        let result = result?;
                        release?;
                        Ok(result)
                    })();
                    if held != 0 {
                        rt.mp_invoke(held, 1, &[])?;
                    }
                    return answer;
                }
                0x0106f266 => {
                    if rt.mp_invoke(widget, 3, &[0x801, 0x157, values[0] as u32])? == 0 {
                        return Ok(g::AEE_EUNSUPPORTED);
                    }
                }
                0x010734f1 => {
                    // WidgetPropEx carries the actual scaled extent, not a
                    // request to resize the widget's layout rectangle.
                    rt.cpu.mem.write_u32(p, 0x010962bd)?;
                    rt.cpu.mem.write_u32(p + 4, 8)?;
                    rt.cpu.mem.write_u32(p + 8, p + 12)?;
                    rt.cpu.mem.write_u32(p + 12, values[0] as u32)?;
                    rt.cpu.mem.write_u32(p + 16, values[1] as u32)?;
                    if rt.mp_invoke(widget, 3, &[0x801, 0x600, p])? == 0 {
                        return Ok(g::AEE_EUNSUPPORTED);
                    }
                }
                0x01071964 => {
                    let delta = values[0].saturating_sub(previous.first().copied().unwrap_or(0));
                    let direction = match desc[2] {
                        1 => 105,
                        2 => 106,
                        3 => 115,
                        4 => 116,
                        _ => return Ok(g::AEE_EBADPARM),
                    };
                    if rt.mp_invoke(widget, 3, &[0x900, direction, delta as u32])? == 0 {
                        return Ok(g::AEE_EUNSUPPORTED);
                    }
                }
                _ => return Ok(g::AEE_ECLASSNOTSUPPORT),
            }
            Ok(0)
        })?;
        if result != 0 {
            return Ok(result);
        }
        let observed = if interference != 0 {
            match self.mp_transition_snapshot(owner)? {
                Ok(values) => values,
                Err(err) => return Ok(err),
            }
        } else {
            Vec::new()
        };
        let done = step >= steps || scroller_done;
        let t = self.mp.transitions.get_mut(&owner).unwrap();
        t.started = true;
        t.ended = done;
        t.previous = values;
        t.observed = observed;
        t.properties.insert(CURRENT_STEP, vec![step.min(steps)]);
        t.properties.insert(CURRENT_TIME, vec![time]);
        self.cpu
            .mem
            .write_u32(status, if done && !repeat { 1 } else { 2 })?;
        if first {
            self.mp_transition_signal(owner, START_SIGNAL)?;
        }
        self.mp_transition_signal(owner, STEP_SIGNAL)?;
        if done && !old_ended {
            self.mp_transition_signal(owner, END_SIGNAL)?;
        }
        Ok(0)
    }
}
