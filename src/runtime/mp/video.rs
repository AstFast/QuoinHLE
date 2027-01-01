use super::*;
use crate::display::Rect;
mod codec;

pub(super) struct Video {
    bytes: Arc<[u8]>,
    pipe: Option<codec::Pipeline>,
    next: Option<codec::Picture>,
    current: Option<codec::Picture>,
    bitmap: u32,
    filename: Option<String>,
    descriptor: [u32; 3],
    state: u32,
    position: u32,
    anchor: u32,
    rate: (u32, u32),
    rect: Option<Rect>,
    rotation: u32,
    repeat: u32,
    remaining: u32,
    enabled: u32,
    muted: bool,
    tick: u32,
    last_tick: u32,
    recording: Vec<oxideav_core::VideoFrame>,
    capture_size: [u32; 2],
}

impl Default for Video {
    fn default() -> Self {
        Self {
            bytes: Arc::from([]),
            pipe: None,
            next: None,
            current: None,
            bitmap: 0,
            filename: None,
            descriptor: [0; 3],
            state: g::MM_STATE_IDLE,
            position: 0,
            anchor: 0,
            rate: (1, 1),
            rect: None,
            rotation: 0,
            repeat: 1,
            remaining: 1,
            enabled: g::MM_CAPS_AUDIO | g::MM_CAPS_VIDEO,
            muted: false,
            tick: 250,
            last_tick: 0,
            recording: Vec::new(),
            capture_size: [0, 0],
        }
    }
}

impl Video {
    fn position(&self, now: u32) -> u32 {
        if self.state == g::MM_STATE_PLAY || self.state == g::MM_STATE_RECORD {
            self.position.saturating_add(
                ((now.saturating_sub(self.anchor) as u64 * self.rate.0 as u64)
                    / self.rate.1.max(1) as u64)
                    .min(u32::MAX as u64) as u32,
            )
        } else {
            self.position
        }
    }
    fn duration(&self) -> Option<u32> {
        self.pipe.as_ref().map(|p| p.duration)
    }
}

impl Runtime {
    pub(in crate::runtime) fn mp_video_probe(&self, bytes: &[u8]) -> bool {
        bytes.get(4..8) == Some(b"ftyp") && codec::Pipeline::open(Arc::from(bytes)).is_ok()
    }
    pub(super) fn mp_init_video(&mut self, owner: u32, class: u32) {
        self.mp.videos.insert(owner, Video::default());
        self.players.insert(
            owner,
            Player {
                media: class,
                volume: g::AEE_MAX_VOLUME,
                rate_num: 1,
                rate_den: 1,
                ..Default::default()
            },
        );
    }

    fn mp_video_cancel(&mut self, owner: u32) {
        self.timers.retain(|timer| {
            !(timer.user == owner && self.host_fns.get(&timer.pfn) == Some(&HostFn::MpVideoTick))
        });
    }

    pub(super) fn mp_drop_video(&mut self, owner: u32) -> Result<(), Error> {
        self.mp_video_cancel(owner);
        if let Some(video) = self.mp.videos.remove(&owner) {
            if video.bitmap != 0 {
                self.mp_invoke(video.bitmap, 1, &[])?;
            }
            if let Some(player) = self.players.remove(&owner) {
                self.cpu.mem.free(player.notify);
                self.cpu.mem.free(player.media_buffer);
                self.cpu.mem.free(player.name_buffer);
            }
        }
        Ok(())
    }

    fn mp_video_news(&mut self, owner: u32, cmd: u32, status: u32, data: u32, size: u32) {
        self.queue.push_back(Job::Media {
            player: owner,
            cmd,
            status,
            data,
            size,
        });
    }

    pub(in crate::runtime) fn mp_video_data(
        &mut self,
        owner: u32,
        descriptor: u32,
    ) -> Result<u32, Error> {
        if descriptor == 0 {
            return Ok(g::AEE_EBADPARM);
        }
        if matches!(
            self.mp.videos[&owner].state,
            g::MM_STATE_PLAY
                | g::MM_STATE_RECORD
                | g::MM_STATE_PLAY_PAUSE
                | g::MM_STATE_RECORD_PAUSE
        ) {
            return Ok(g::AEE_EBADSTATE);
        }
        let data = [
            self.cpu.mem.read_u32(descriptor)?,
            self.cpu.mem.read_u32(descriptor + 4)?,
            self.cpu.mem.read_u32(descriptor + 8)?,
        ];
        if data[1] == 0 {
            return Ok(g::AEE_EBADPARM);
        }
        let mut filename = None;
        let bytes = match data[0] {
            g::MMD_BUFFER => {
                if data[2] == 0 || data[2] > 64 << 20 {
                    return Ok(g::AEE_EBADPARM);
                }
                self.cpu.mem.read_bytes(data[1], data[2] as usize)?
            }
            g::MMD_FILE_NAME => {
                let name = self.cstring(data[1])?;
                let bytes = match self.volume.open(&name, g::_OFM_READ) {
                    Ok(file) => self.volume.read(&file, 64 << 20),
                    Err(_) => Vec::new(),
                };
                filename = Some(name);
                bytes
            }
            _ => return Ok(g::AEE_EUNSUPPORTED),
        };
        let bytes: Arc<[u8]> = bytes.into();
        let (pipe, next) = if bytes.is_empty() {
            (None, None)
        } else {
            let mut pipe = match codec::Pipeline::open(bytes.clone()) {
                Ok(p) => p,
                Err(e) => {
                    self.display.note(format!("IMediaVideo::SetMediaParm: {e}"));
                    return Ok(g::AEE_EINVALIDFORMAT);
                }
            };
            let next = match pipe.next() {
                Ok(p) => p,
                Err(e) => {
                    self.display.note(format!("IMediaVideo::decode: {e}"));
                    return Ok(g::AEE_EINVALIDFORMAT);
                }
            };
            if next.is_none() {
                return Ok(g::AEE_EINVALIDFORMAT);
            }
            (Some(pipe), next)
        };
        let buffer = if bytes.is_empty() {
            0
        } else {
            let p = self.cpu.mem.alloc(bytes.len() as u32, 4)?;
            self.cpu.mem.write_bytes(p, &bytes)?;
            p
        };
        let name_buffer = if let Some(name) = &filename {
            let p = self.cpu.mem.alloc(name.len() as u32 + 1, 1)?;
            self.cpu.mem.write_bytes(p, name.as_bytes())?;
            self.cpu.mem.write_u8(p + name.len() as u32, 0)?;
            p
        } else {
            0
        };
        let old_bitmap = self.mp.videos[&owner].bitmap;
        let video = self.mp.videos.get_mut(&owner).unwrap();
        video.bytes = bytes;
        video.pipe = pipe;
        video.next = next;
        video.current = None;
        video.bitmap = 0;
        video.filename = filename;
        video.descriptor = [
            data[0],
            if name_buffer != 0 {
                name_buffer
            } else {
                buffer
            },
            data[2],
        ];
        video.state = g::MM_STATE_READY;
        video.position = 0;
        if old_bitmap != 0 {
            self.mp_invoke(old_bitmap, 1, &[])?;
        }
        let mut player = self.players[&owner];
        self.cpu.mem.free(player.media_buffer);
        self.cpu.mem.free(player.name_buffer);
        player.name_buffer = name_buffer;
        player.media_buffer = buffer;
        player.input = g::SDT_BUFFER;
        player.data = buffer;
        player.size = self.mp.videos[&owner].bytes.len() as u32;
        player.position = 0;
        self.players.insert(owner, player);
        if buffer != 0 {
            self.note_audio_source(&player);
        }
        Ok(0)
    }

    fn mp_video_schedule(&mut self, owner: u32) -> Result<(), Error> {
        self.mp_video_cancel(owner);
        let video = &self.mp.videos[&owner];
        if !matches!(video.state, g::MM_STATE_PLAY | g::MM_STATE_RECORD) {
            return Ok(());
        }
        let pfn = self.host_fn(HostFn::MpVideoTick)?;
        let video = &self.mp.videos[&owner];
        let at = video.position(self.clock_ms);
        let delay = if video.state == g::MM_STATE_RECORD {
            100
        } else {
            let next = video
                .next
                .as_ref()
                .map(|f| f.ms)
                .unwrap_or_else(|| video.duration().unwrap_or(at));
            let media_delay = next.saturating_sub(at).max(1);
            let delay = (media_delay as u64 * video.rate.1 as u64)
                .div_ceil(video.rate.0.max(1) as u64)
                .min(u32::MAX as u64) as u32;
            if video.tick == 0 {
                delay
            } else {
                delay.min(video.tick)
            }
        };
        self.timers.push(Timer {
            due: self.clock_ms.saturating_add(delay.max(1)),
            pfn,
            user: owner,
            owner: self.applet,
        });
        Ok(())
    }

    fn mp_video_bitmap(&mut self, owner: u32) -> Result<u32, Error> {
        if self.mp.videos[&owner].bitmap != 0 {
            return Ok(self.mp.videos[&owner].bitmap);
        }
        let Some(frame) = &self.mp.videos[&owner].current else {
            return Ok(0);
        };
        let image = frame.image.clone();
        let bitmap = self.raster(&image)?;
        self.mp.videos.get_mut(&owner).unwrap().bitmap = bitmap;
        Ok(bitmap)
    }

    fn mp_video_render(&mut self, owner: u32) -> Result<(), Error> {
        let v = &self.mp.videos[&owner];
        if v.enabled & g::MM_CAPS_VIDEO == 0 {
            return Ok(());
        }
        let Some(picture) = &v.current else {
            return Ok(());
        };
        let source = picture.image.clone();
        let rotation = v.rotation;
        let dst = self.display.device_bitmap();
        let Some(bitmap) = self.display.bitmap(dst) else {
            return Ok(());
        };
        let rect = v.rect.unwrap_or_else(|| {
            Rect::new(
                0,
                0,
                source.width.min(i16::MAX as usize) as i16,
                source.height.min(i16::MAX as usize) as i16,
            )
        });
        let Some(area) = rect.clipped(Rect::whole(bitmap.width, bitmap.height)) else {
            return Ok(());
        };
        let mut pixels = Vec::with_capacity(area.dx as usize * area.dy as usize * 3);
        let (rw, rh) = if rotation % 180 == 0 {
            (source.width, source.height)
        } else {
            (source.height, source.width)
        };
        for y in 0..area.dy as i32 {
            for x in 0..area.dx as i32 {
                let xx = ((area.x as i32 - rect.x as i32 + x) as usize * rw / rect.dx as usize)
                    .min(rw - 1);
                let yy = ((area.y as i32 - rect.y as i32 + y) as usize * rh / rect.dy as usize)
                    .min(rh - 1);
                let (sx, sy) = match rotation {
                    90 => (yy, source.height - 1 - xx),
                    180 => (source.width - 1 - xx, source.height - 1 - yy),
                    270 => (source.width - 1 - yy, xx),
                    _ => (xx, yy),
                };
                let (r, g, b) = source.rgb(sx, sy);
                pixels.extend_from_slice(&[r, g, b]);
            }
        }
        let image = resource::Bitmap {
            width: area.dx as usize,
            height: area.dy as usize,
            pixels,
            palette: None,
            alpha: resource::Alpha::Opaque,
        };
        let scaled = self.raster(&image)?;
        let answer = self.display.blt_in(
            &mut self.cpu.mem,
            dst,
            area.x as i32,
            area.y as i32,
            area.dx as i32,
            area.dy as i32,
            scaled,
            0,
            0,
            g::AEE_RO_COPY,
        );
        let cleanup = self.mp_invoke(scaled, 1, &[]);
        answer?;
        cleanup?;
        self.display.present_device_bitmap();
        Ok(())
    }

    fn mp_video_advance(&mut self, owner: u32) -> Result<u32, Error> {
        let position = self.mp.videos[&owner].position(self.clock_ms);
        let mut changed = false;
        for _ in 0..4096 {
            if self.mp.videos[&owner]
                .next
                .as_ref()
                .is_none_or(|p| p.ms > position)
            {
                break;
            }
            let v = self.mp.videos.get_mut(&owner).unwrap();
            v.current = v.next.take();
            v.next = match v.pipe.as_mut().unwrap().next() {
                Ok(p) => p,
                Err(e) => {
                    self.display.note(format!("IMediaVideo::decode: {e}"));
                    return Ok(g::AEE_EINVALIDFORMAT);
                }
            };
            changed = true;
        }
        if changed {
            let old = std::mem::take(&mut self.mp.videos.get_mut(&owner).unwrap().bitmap);
            if old != 0 {
                self.mp_invoke(old, 1, &[])?;
            }
            self.mp_video_render(owner)?;
        }
        if let Some(player) = self.players.get_mut(&owner) {
            player.position = position;
        }
        Ok(0)
    }

    pub(in crate::runtime) fn mp_video_tick(&mut self) -> Result<u32, Error> {
        let owner = self.cpu.r[0];
        let Some(video) = self.mp.videos.get(&owner) else {
            return Ok(0);
        };
        if video.state == g::MM_STATE_RECORD {
            let result = self.mp_video_capture(owner)?;
            if result != 0 {
                return Ok(result);
            }
            self.mp_video_schedule(owner)?;
            return Ok(0);
        }
        if video.state != g::MM_STATE_PLAY {
            return Ok(0);
        }
        let err = self.mp_video_advance(owner)?;
        if err != 0 {
            self.mp.videos.get_mut(&owner).unwrap().state = g::MM_STATE_READY;
            self.players.get_mut(&owner).unwrap().playing = false;
            self.mp_video_news(owner, g::MM_CMD_PLAY, g::MM_STATUS_ABORT, err, 4);
            return Ok(err);
        }
        let video = &self.mp.videos[&owner];
        let at = video.position(self.clock_ms);
        let end = video.duration().unwrap_or(0);
        if at >= end {
            let remaining = video.remaining;
            if remaining == 0 || remaining > 1 {
                if remaining > 1 {
                    self.mp.videos.get_mut(&owner).unwrap().remaining -= 1;
                }
                let err = self.mp_video_seek(owner, 0)?;
                if err != 0 {
                    return Ok(err);
                }
            } else {
                let video = self.mp.videos.get_mut(&owner).unwrap();
                video.state = g::MM_STATE_READY;
                video.position = end;
                self.players.get_mut(&owner).unwrap().playing = false;
                self.mp_video_news(owner, g::MM_CMD_PLAY, g::MM_STATUS_DONE, 0, 0);
                return Ok(0);
            }
        }
        let video = self.mp.videos.get_mut(&owner).unwrap();
        if video.tick != 0 && at.saturating_sub(video.last_tick) >= video.tick {
            video.last_tick = at;
            self.mp_video_news(owner, g::MM_CMD_PLAY, g::MM_STATUS_TICK_UPDATE, at, 4);
        }
        self.mp_video_schedule(owner)?;
        Ok(0)
    }

    fn mp_video_seek(&mut self, owner: u32, position: u32) -> Result<u32, Error> {
        let video = &self.mp.videos[&owner];
        let Some(duration) = video.duration() else {
            return Ok(g::AEE_EBADSTATE);
        };
        if position > duration {
            return Ok(g::AEE_EBADPARM);
        }
        let mut pipe = match codec::Pipeline::open(video.bytes.clone()) {
            Ok(p) => p,
            Err(e) => {
                self.display.note(format!("IMediaVideo::Seek: {e}"));
                return Ok(g::AEE_EINVALIDFORMAT);
            }
        };
        let (mut current, mut next) = (None, None);
        for _ in 0..100000 {
            match pipe.next() {
                Ok(Some(p)) if p.ms <= position => current = Some(p),
                Ok(p) => {
                    next = p;
                    break;
                }
                Err(e) => {
                    self.display.note(format!("IMediaVideo::Seek: {e}"));
                    return Ok(g::AEE_EINVALIDFORMAT);
                }
            }
        }
        let video = self.mp.videos.get_mut(&owner).unwrap();
        let old = std::mem::take(&mut video.bitmap);
        video.pipe = Some(pipe);
        video.current = current;
        video.next = next;
        video.position = position;
        video.anchor = self.clock_ms;
        if old != 0 {
            self.mp_invoke(old, 1, &[])?;
        }
        self.players.get_mut(&owner).unwrap().position = position;
        self.mp_video_render(owner)?;
        self.mp_video_schedule(owner)?;
        Ok(0)
    }

    pub(super) fn mp_video(&mut self, owner: u32, slot: u32) -> Result<u32, Error> {
        match slot {
            3 => {
                let [pfn, user] = self.args()?;
                let player = self.players.get_mut(&owner).unwrap();
                player.pfn = pfn;
                player.user = user;
                Ok(0)
            }
            4 => {
                let [parm, p1, p2] = self.args()?;
                self.mp_video_set(owner, parm, p1, p2)
            }
            5 => {
                let [parm, p1, p2] = self.args()?;
                self.mp_video_get(owner, parm, p1, p2)
            }
            6 => {
                let video = &self.mp.videos[&owner];
                if video.state != g::MM_STATE_READY || video.pipe.is_none() {
                    return Ok(g::AEE_EBADSTATE);
                }
                let position = if video.position >= video.duration().unwrap_or(0) {
                    0
                } else {
                    video.position
                };
                let result = self.mp_video_seek(owner, position)?;
                if result != 0 {
                    return Ok(result);
                }
                let video = self.mp.videos.get_mut(&owner).unwrap();
                video.state = g::MM_STATE_PLAY;
                video.anchor = self.clock_ms;
                video.remaining = video.repeat;
                video.last_tick = video.position;
                self.players.get_mut(&owner).unwrap().playing = true;
                self.mp_video_news(owner, g::MM_CMD_PLAY, g::MM_STATUS_START, 0, 0);
                self.mp_video_advance(owner)?;
                self.mp_video_schedule(owner)?;
                Ok(0)
            }
            7 => self.mp_video_record(owner),
            8 => {
                let state = self.mp.videos[&owner].state;
                if matches!(state, g::MM_STATE_IDLE | g::MM_STATE_READY) {
                    return Ok(g::AEE_EBADSTATE);
                }
                if state == g::MM_STATE_RECORD || state == g::MM_STATE_RECORD_PAUSE {
                    return self.mp_video_finish_record(owner);
                }
                self.mp_video_cancel(owner);
                let video = self.mp.videos.get_mut(&owner).unwrap();
                video.state = g::MM_STATE_READY;
                video.position = 0;
                self.players.get_mut(&owner).unwrap().playing = false;
                self.mp_video_news(owner, g::MM_CMD_PLAY, g::MM_STATUS_ABORT, 0, 0);
                Ok(0)
            }
            9 => {
                let [reference, delta] = self.args()?;
                let video = &self.mp.videos[&owner];
                let base = match reference & 0xff {
                    g::MM_SEEK_START => 0,
                    g::MM_SEEK_CURRENT => video.position(self.clock_ms),
                    g::MM_SEEK_END => video.duration().unwrap_or(0),
                    _ => return Ok(g::AEE_EUNSUPPORTED),
                };
                let target = base as i64 + delta as i32 as i64;
                if target < 0 || target > u32::MAX as i64 {
                    return Ok(g::AEE_EBADPARM);
                }
                let result = self.mp_video_seek(owner, target as u32)?;
                if result == 0 {
                    self.mp_video_news(owner, g::MM_CMD_PLAY, g::MM_STATUS_SEEK, 0, 0);
                }
                Ok(result)
            }
            10 => {
                let video = self.mp.videos.get_mut(&owner).unwrap();
                let state = video.state;
                if !matches!(state, g::MM_STATE_PLAY | g::MM_STATE_RECORD) {
                    return Ok(g::AEE_EBADSTATE);
                }
                video.position = video.position(self.clock_ms);
                video.state = if state == g::MM_STATE_PLAY {
                    g::MM_STATE_PLAY_PAUSE
                } else {
                    g::MM_STATE_RECORD_PAUSE
                };
                let at = video.position;
                self.players.get_mut(&owner).unwrap().playing = false;
                self.mp_video_cancel(owner);
                self.mp_video_news(
                    owner,
                    if state == g::MM_STATE_PLAY {
                        g::MM_CMD_PLAY
                    } else {
                        g::MM_CMD_RECORD
                    },
                    g::MM_STATUS_PAUSE,
                    at,
                    4,
                );
                Ok(0)
            }
            11 => {
                let video = self.mp.videos.get_mut(&owner).unwrap();
                let state = video.state;
                if !matches!(state, g::MM_STATE_PLAY_PAUSE | g::MM_STATE_RECORD_PAUSE) {
                    return Ok(g::AEE_EBADSTATE);
                }
                video.anchor = self.clock_ms;
                video.state = if state == g::MM_STATE_PLAY_PAUSE {
                    g::MM_STATE_PLAY
                } else {
                    g::MM_STATE_RECORD
                };
                self.players.get_mut(&owner).unwrap().playing = state == g::MM_STATE_PLAY_PAUSE;
                self.mp_video_news(
                    owner,
                    if state == g::MM_STATE_PLAY_PAUSE {
                        g::MM_CMD_PLAY
                    } else {
                        g::MM_CMD_RECORD
                    },
                    g::MM_STATUS_RESUME,
                    0,
                    0,
                );
                self.mp_video_schedule(owner)?;
                Ok(0)
            }
            12 => {
                let Some(duration) = self.mp.videos[&owner].duration() else {
                    return Ok(g::AEE_EBADSTATE);
                };
                self.mp_video_news(
                    owner,
                    g::MM_CMD_GETTOTALTIME,
                    g::MM_STATUS_DONE,
                    duration,
                    4,
                );
                Ok(0)
            }
            13 => {
                let [changing] = self.args()?;
                if changing != 0 {
                    self.cpu.mem.write_u8(changing, 0)?;
                }
                Ok(self.mp.videos[&owner].state)
            }
            _ => unreachable!(),
        }
    }

    fn mp_video_set(&mut self, owner: u32, parm: u32, p1: u32, p2: u32) -> Result<u32, Error> {
        match parm {
            g::MM_PARM_MEDIA_DATA => self.mp_video_data(owner, p1),
            g::MM_PARM_RECT => {
                if p1 == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                let rect = Rect::read(&self.cpu.mem, p1)?;
                if rect.is_empty() {
                    return Ok(g::AEE_EBADPARM);
                }
                self.mp.videos.get_mut(&owner).unwrap().rect = Some(rect);
                self.mp_video_render(owner)?;
                Ok(0)
            }
            g::MM_PARM_PLAY_REPEAT => {
                self.mp.videos.get_mut(&owner).unwrap().repeat = p1;
                Ok(0)
            }
            g::MM_PARM_TICK_TIME => {
                self.mp.videos.get_mut(&owner).unwrap().tick = p1;
                self.mp_video_schedule(owner)?;
                Ok(0)
            }
            g::MM_PARM_RATE => {
                let num = p1 & 0xffff;
                let den = (p1 >> 16).max(1);
                if num == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                let v = self.mp.videos.get_mut(&owner).unwrap();
                v.position = v.position(self.clock_ms);
                v.anchor = self.clock_ms;
                v.rate = (num, den);
                let player = self.players.get_mut(&owner).unwrap();
                player.rate_num = num;
                player.rate_den = den;
                self.mp_video_schedule(owner)?;
                Ok(0)
            }
            g::MM_PARM_VOLUME => {
                if p1 > g::AEE_MAX_VOLUME {
                    return Ok(g::AEE_EBADPARM);
                }
                let player = self.players.get_mut(&owner).unwrap();
                player.volume = p1;
                player.volume_set = true;
                Ok(0)
            }
            g::MM_PARM_MUTE => {
                if p1 > 1 {
                    return Ok(g::AEE_EBADPARM);
                }
                self.mp.videos.get_mut(&owner).unwrap().muted = p1 != 0;
                self.players.get_mut(&owner).unwrap().ear_mute =
                    (p1 != 0 || self.mp.videos[&owner].enabled & g::MM_CAPS_AUDIO == 0) as u32;
                Ok(0)
            }
            g::MM_PARM_ENABLE => {
                if p1 & !(g::MM_CAPS_AUDIO | g::MM_CAPS_VIDEO) != 0 {
                    return Ok(g::AEE_EUNSUPPORTED);
                }
                self.mp.videos.get_mut(&owner).unwrap().enabled = p1;
                self.players.get_mut(&owner).unwrap().ear_mute =
                    (self.mp.videos[&owner].muted || p1 & g::MM_CAPS_AUDIO == 0) as u32;
                Ok(0)
            }
            0x1101 => {
                let degree = (p1 as i32).rem_euclid(360);
                self.mp.videos.get_mut(&owner).unwrap().rotation =
                    (((degree + 45) / 90) % 4 * 90) as u32;
                self.mp_video_render(owner)?;
                Ok(0)
            }
            _ => {
                let _ = p2;
                Ok(g::AEE_EUNSUPPORTED)
            }
        }
    }

    fn mp_video_get(&mut self, owner: u32, parm: u32, p1: u32, p2: u32) -> Result<u32, Error> {
        if p1 == 0 {
            return Ok(g::AEE_EBADPARM);
        }
        let video = &self.mp.videos[&owner];
        let player = self.players[&owner];
        let value = match parm {
            g::MM_PARM_MEDIA_DATA => {
                let data = video.descriptor;
                for (i, v) in data.iter().enumerate() {
                    self.cpu.mem.write_u32(p1 + i as u32 * 4, *v)?;
                }
                return Ok(0);
            }
            g::MM_PARM_RECT => {
                let rect = video.rect.unwrap_or(Rect::EMPTY);
                rect.write(&mut self.cpu.mem, p1)?;
                return Ok(0);
            }
            g::MM_PARM_CLSID => self.mp.instances[&owner].class,
            g::MM_PARM_CAPS => {
                g::MM_CAPS_VIDEO
                    | if video.pipe.as_ref().is_some_and(|p| p.has_audio) {
                        g::MM_CAPS_AUDIO
                    } else {
                        0
                    }
            }
            g::MM_PARM_ENABLE => video.enabled,
            g::MM_PARM_VOLUME => player.volume,
            g::MM_PARM_MUTE => video.muted as u32,
            g::MM_PARM_TICK_TIME => video.tick,
            g::MM_PARM_PLAY_REPEAT => video.repeat,
            g::MM_PARM_RATE => video.rate.0 | (video.rate.1 << 16),
            g::MM_PARM_POS => {
                let at = video.position(self.clock_ms);
                if p2 != 0 {
                    self.cpu.mem.write_u32(p2, at)?;
                }
                at
            }
            g::MM_PARM_FRAME => {
                self.mp_video_advance(owner)?;
                let bitmap = self.mp_video_bitmap(owner)?;
                if bitmap == 0 {
                    return Ok(g::AEE_EBADSTATE);
                }
                self.mp_invoke(bitmap, 0, &[])?;
                bitmap
            }
            g::MM_PARM_SEEK_CAPS => {
                self.cpu.mem.write_u32(p1, 1 << g::MM_SEEK_MODE_TIME)?;
                if p2 != 0 {
                    self.cpu.mem.write_u32(p2, 4)?;
                }
                return Ok(0);
            }
            0x1101 => video.rotation,
            0x110d => {
                let ty = self.cpu.mem.read_u32(p1)?;
                let capacity = self.cpu.mem.read_u32(p1 + 4)?;
                let out = self.cpu.mem.read_u32(p1 + 8)?;
                let Some(pipe) = video.pipe.as_ref() else {
                    return Ok(g::AEE_EBADSTATE);
                };
                let value = match ty {
                    1 => pipe.duration,
                    2 => video.bytes.len() as u32,
                    9 => 0,
                    10 => (!pipe.has_audio) as u32,
                    11 => 1,
                    12 => pipe.width,
                    13 => pipe.height,
                    _ => return Ok(g::AEE_EUNSUPPORTED),
                };
                self.cpu.mem.write_u32(p1 + 4, 4)?;
                if out != 0 {
                    if capacity < 4 {
                        return Ok(g::AEE_EBUFFERTOOSMALL);
                    }
                    self.cpu.mem.write_u32(out, value)?;
                }
                return Ok(0);
            }
            _ => return Ok(g::AEE_EUNSUPPORTED),
        };
        self.cpu.mem.write_u32(p1, value)?;
        Ok(0)
    }

    fn mp_video_record(&mut self, owner: u32) -> Result<u32, Error> {
        let v = &self.mp.videos[&owner];
        if v.state != g::MM_STATE_READY || v.filename.is_none() {
            return Ok(g::AEE_EBADSTATE);
        }
        let bitmap =
            self.display
                .bitmap(self.display.device_bitmap())
                .ok_or(HleError::NotAnObject {
                    addr: self.display.device_bitmap(),
                })?;
        let size = [
            (bitmap.width as u32).div_ceil(16) * 16,
            (bitmap.height as u32).div_ceil(16) * 16,
        ];
        if size[0] as u64 * size[1] as u64 > 2 << 20 {
            return Ok(g::AEE_EUNSUPPORTED);
        }
        let v = self.mp.videos.get_mut(&owner).unwrap();
        v.recording.clear();
        v.capture_size = size;
        v.state = g::MM_STATE_RECORD;
        v.position = 0;
        v.anchor = self.clock_ms;
        self.mp_video_news(owner, g::MM_CMD_RECORD, g::MM_STATUS_START, 0, 0);
        let result = self.mp_video_capture(owner)?;
        if result != 0 {
            return Ok(result);
        }
        self.mp_video_schedule(owner)?;
        Ok(0)
    }

    fn mp_video_capture(&mut self, owner: u32) -> Result<u32, Error> {
        let v = &self.mp.videos[&owner];
        let [w, h] = v.capture_size;
        let n = v.recording.len();
        if (n as u64 + 1) * w as u64 * h as u64 * 3 / 2 > 64 << 20 {
            return self.mp_video_finish_record(owner);
        }
        let bitmap = self.display.device_bitmap();
        let info = self
            .display
            .bitmap(bitmap)
            .ok_or(HleError::NotAnObject { addr: bitmap })?;
        let mut image = resource::Bitmap {
            width: w as usize,
            height: h as usize,
            pixels: vec![0; w as usize * h as usize * 3],
            palette: None,
            alpha: resource::Alpha::Opaque,
        };
        self.mp_temp(4, |rt, p| {
            for y in 0..(info.height as u32).min(h) {
                for x in 0..(info.width as u32).min(w) {
                    rt.display.get_pixel(&mut rt.cpu.mem, bitmap, x, y, p)?;
                    let value = rt.cpu.mem.read_u32(p)?;
                    let (r, g, b) = crate::device::split_rgb(rt.display.pixel_rgb(
                        &rt.cpu.mem,
                        bitmap,
                        value,
                    )?);
                    let i = (y as usize * w as usize + x as usize) * 3;
                    image.pixels[i..i + 3].copy_from_slice(&[r, g, b]);
                }
            }
            Ok(())
        })?;
        let frame = codec::rgb_to_yuv(&image, n as i64);
        self.mp
            .videos
            .get_mut(&owner)
            .unwrap()
            .recording
            .push(frame);
        Ok(0)
    }

    fn mp_video_finish_record(&mut self, owner: u32) -> Result<u32, Error> {
        self.mp_video_cancel(owner);
        let video = self.mp.videos.get_mut(&owner).unwrap();
        let frames = std::mem::take(&mut video.recording);
        let [w, h] = video.capture_size;
        let filename = video.filename.clone().unwrap();
        video.position = video.position(self.clock_ms);
        video.state = g::MM_STATE_READY;
        let bytes = match codec::encode(frames, w, h) {
            Ok(b) => b,
            Err(e) => {
                self.display.note(format!("IMediaVideo::Record: {e}"));
                self.mp_video_news(
                    owner,
                    g::MM_CMD_RECORD,
                    g::MM_STATUS_ABORT,
                    g::AEE_EFAILED,
                    4,
                );
                return Ok(g::AEE_EFAILED);
            }
        };
        let mut file = match self
            .volume
            .open(&filename, g::_OFM_CREATE | g::_OFM_READWRITE)
        {
            Ok(f) => f,
            Err(e) => return Ok(e),
        };
        match self.volume.write(&mut file, &bytes) {
            Ok(count) if count == bytes.len() as u32 => {}
            Ok(_) => return Ok(g::AEE_EFAILED),
            Err(e) => return Ok(e),
        }
        let buffer = self.cpu.mem.alloc(bytes.len() as u32, 4)?;
        self.cpu.mem.write_bytes(buffer, &bytes)?;
        let bytes: Arc<[u8]> = bytes.into();
        let mut pipe = match codec::Pipeline::open(bytes.clone()) {
            Ok(p) => p,
            Err(e) => {
                self.cpu.mem.free(buffer);
                self.display.note(format!("IMediaVideo::Record: {e}"));
                return Ok(g::AEE_EINVALIDFORMAT);
            }
        };
        let next = pipe.next().map_err(|why| HleError::Unsupported {
            what: format!("recorded video: {why}"),
        })?;
        let video = self.mp.videos.get_mut(&owner).unwrap();
        let bitmap = std::mem::take(&mut video.bitmap);
        video.bytes = bytes;
        video.pipe = Some(pipe);
        video.current = None;
        video.next = next;
        video.position = 0;
        if bitmap != 0 {
            self.mp_invoke(bitmap, 1, &[])?;
        }
        let mut player = self.players[&owner];
        self.cpu.mem.free(player.media_buffer);
        player.media_buffer = buffer;
        player.data = buffer;
        player.size = self.mp.videos[&owner].bytes.len() as u32;
        player.input = g::SDT_BUFFER;
        self.players.insert(owner, player);
        self.note_audio_source(&player);
        self.mp_video_news(owner, g::MM_CMD_RECORD, g::MM_STATUS_DONE, 0, 0);
        Ok(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn create(rt: &mut Runtime) -> u32 {
        rt.mp_temp(4, |rt, p| {
            assert_eq!(rt.mp_create(g::AEECLSID_MEDIAMPEG4, p)?, 0);
            Ok(rt.cpu.mem.read_u32(p)?)
        })
        .unwrap()
    }
    fn fixture() -> Vec<u8> {
        let frames = [[220, 30, 30], [20, 40, 220]]
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let image = resource::Bitmap {
                    width: 16,
                    height: 16,
                    pixels: c.repeat(256),
                    palette: None,
                    alpha: resource::Alpha::Opaque,
                };
                codec::rgb_to_yuv(&image, i as i64)
            })
            .collect();
        codec::encode(frames, 16, 16).unwrap()
    }
    #[test]
    fn mp_video_pause_seek_frame_references_and_end_use_the_virtual_clock() {
        let mut rt = Runtime::new();
        let owner = create(&mut rt);
        let bytes = fixture();
        let data = rt.cpu.mem.alloc(bytes.len() as u32, 4).unwrap();
        rt.cpu.mem.write_bytes(data, &bytes).unwrap();
        let p = rt.cpu.mem.alloc(32, 4).unwrap();
        for (i, v) in [g::MMD_BUFFER, data, bytes.len() as u32].iter().enumerate() {
            rt.cpu.mem.write_u32(p + i as u32 * 4, *v).unwrap();
        }
        assert_eq!(
            rt.mp_invoke(owner, 4, &[g::MM_PARM_MEDIA_DATA, p, 0])
                .unwrap(),
            0
        );
        rt.cpu.mem.free(data);
        assert_eq!(rt.mp_invoke(owner, 6, &[]).unwrap(), 0);
        rt.pump(40).unwrap();
        assert_eq!(rt.mp_invoke(owner, 10, &[]).unwrap(), 0);
        let position = rt.mp.videos[&owner].position;
        rt.pump(100).unwrap();
        assert_eq!(rt.mp.videos[&owner].position(rt.clock_ms), position);
        assert_eq!(rt.mp_invoke(owner, 9, &[g::MM_SEEK_START, 150]).unwrap(), 0);
        assert_eq!(
            rt.mp_invoke(owner, 5, &[g::MM_PARM_FRAME, p + 16, 0])
                .unwrap(),
            0
        );
        let bitmap = rt.cpu.mem.read_u32(p + 16).unwrap();
        rt.display
            .get_pixel(&mut rt.cpu.mem, bitmap, 1, 1, p + 20)
            .unwrap();
        let pixel = rt.cpu.mem.read_u32(p + 20).unwrap();
        let (_, _, blue) = crate::device::split_rgb(crate::display::native_to_rgb(pixel));
        assert!(blue > 150);
        assert_eq!(rt.mp_invoke(owner, 11, &[]).unwrap(), 0);
        rt.pump(100).unwrap();
        assert_eq!(rt.mp.videos[&owner].state, g::MM_STATE_READY);
        rt.mp_invoke(owner, 1, &[]).unwrap();
        assert!(rt.display.bitmap(bitmap).is_some());
        rt.mp_invoke(bitmap, 1, &[]).unwrap();
        assert!(rt.display.bitmap(bitmap).is_none());
        rt.cpu.mem.heap_audit().unwrap();
    }

    #[test]
    fn mp_video_records_only_virtual_pixels_and_reopens_the_finished_file() {
        let mut rt = Runtime::new();
        let owner = create(&mut rt);
        let p = rt.cpu.mem.alloc(64, 4).unwrap();
        rt.cpu.mem.write_bytes(p + 16, b"capture.mp4\0").unwrap();
        rt.cpu.mem.write_u32(p, g::MMD_FILE_NAME).unwrap();
        rt.cpu.mem.write_u32(p + 4, p + 16).unwrap();
        assert_eq!(
            rt.mp_invoke(owner, 4, &[g::MM_PARM_MEDIA_DATA, p, 0])
                .unwrap(),
            0
        );
        assert_eq!(rt.mp_invoke(owner, 7, &[]).unwrap(), 0);
        rt.pump(110).unwrap();
        assert_eq!(rt.mp_invoke(owner, 8, &[]).unwrap(), 0);
        let file = rt.volume.open("capture.mp4", g::_OFM_READ).unwrap();
        let bytes = rt.volume.read(&file, 64 << 20);
        assert_eq!(bytes.get(4..8), Some(b"ftyp".as_slice()));
        let mut pipe = codec::Pipeline::open(bytes.into()).unwrap();
        assert!(pipe.next().unwrap().is_some());
        assert!(pipe.duration >= 100);
        assert!(rt.mp.videos[&owner].duration().is_some());
        rt.cpu.mem.heap_audit().unwrap();
    }
}
