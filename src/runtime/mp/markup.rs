//! Markup indices are UTF-16 code units, matching text-model selections.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Tag {
    pub start: usize,
    pub length: usize,
    pub name: Vec<u16>,
    pub guest: u32,
}

pub(super) fn parse(input: &[u16]) -> Result<(Vec<u16>, Vec<Tag>), ()> {
    let mut plain = Vec::new();
    let mut tags = Vec::new();
    let mut open: Vec<(usize, Vec<u16>)> = Vec::new();
    let mut i = 0;
    while i < input.len() {
        if input[i] != b'[' as u16 {
            plain.push(input[i]);
            i += 1;
            continue;
        }
        if input.get(i + 1) == Some(&(b'[' as u16)) {
            plain.push(b'[' as u16);
            i += 2;
            continue;
        }
        let end = input[i + 1..]
            .iter()
            .position(|c| *c == b']' as u16)
            .map(|n| i + 1 + n)
            .ok_or(())?;
        let name = &input[i + 1..end];
        if name.is_empty() || name[0] == b'/' as u16 {
            let index = if name.is_empty() {
                open.len().checked_sub(1).ok_or(())?
            } else {
                open.iter().rposition(|(_, n)| n == &name[1..]).ok_or(())?
            };
            let (start, name) = open.remove(index);
            if plain.len() == start {
                return Err(());
            }
            tags.push(Tag {
                start,
                length: plain.len() - start,
                name,
                guest: 0,
            });
        } else {
            if name.contains(&(b'[' as u16)) || open.len() >= 1024 {
                return Err(());
            }
            open.push((plain.len(), name.to_vec()));
        }
        i = end + 1;
    }
    if !open.is_empty() {
        return Err(());
    }
    tags.sort_by_key(|t| t.start);
    Ok((plain, tags))
}

pub(super) fn serialize(text: &[u16], tags: &[Tag]) -> Vec<u16> {
    let mut result = Vec::new();
    for at in 0..=text.len() {
        let mut closing: Vec<_> = tags.iter().filter(|t| t.start + t.length == at).collect();
        closing.sort_by_key(|t| std::cmp::Reverse(t.start));
        for tag in closing {
            result.extend([b'[' as u16, b'/' as u16]);
            result.extend_from_slice(&tag.name);
            result.push(b']' as u16);
        }
        let mut opening: Vec<_> = tags.iter().filter(|t| t.start == at).collect();
        opening.sort_by_key(|t| std::cmp::Reverse(t.length));
        for tag in opening {
            result.push(b'[' as u16);
            result.extend_from_slice(&tag.name);
            result.push(b']' as u16);
        }
        if let Some(c) = text.get(at) {
            result.push(*c);
            if *c == b'[' as u16 {
                result.push(*c);
            }
        }
    }
    result
}

pub(super) fn replace(tags: &mut Vec<Tag>, start: usize, end: usize, inserted: usize) {
    let map = |point: usize, right: bool| {
        if point < start {
            point
        } else if point > end || point == end && right {
            point.saturating_sub(end - start).saturating_add(inserted)
        } else if right {
            start.saturating_add(inserted)
        } else {
            start
        }
    };
    for tag in tags.iter_mut() {
        let first = map(tag.start, false);
        let last = map(tag.start + tag.length, true);
        tag.start = first;
        tag.length = last.saturating_sub(first);
    }
    tags.retain(|t| t.length != 0);
}

#[cfg(test)]
mod tests {
    use super::*;
    fn u(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }
    #[test]
    fn mp_markup_roundtrips_nested_overlapping_tags_and_escaped_brackets() {
        for input in [
            "[bold]甲[red]乙[/red]丙[]",
            "[[12345]",
            "[a]one[b]two[/a]three[/b]",
            "[bold]🙂[]",
        ] {
            let (text, tags) = parse(&u(input)).unwrap();
            let back = serialize(&text, &tags);
            let (again, ranges) = parse(&back).unwrap();
            assert_eq!(again, text);
            assert_eq!(ranges, tags);
        }
        let (text, tags) = parse(&u("[bold]🙂[]")).unwrap();
        assert_eq!(text.len(), 2);
        assert_eq!(tags[0].length, 2);
    }
    #[test]
    fn mp_markup_refuses_unbalanced_tags_without_a_partial_model() {
        for input in [
            "[a]missing close",
            "[/a]",
            "[broken",
            "[]",
            "[a][/b]",
            "[a][]",
        ] {
            assert!(parse(&u(input)).is_err(), "{input}");
        }
    }
    #[test]
    fn mp_markup_tracks_text_replacement_and_removes_deleted_ranges() {
        let (_, mut tags) = parse(&u("ab[b]cdef[]gh")).unwrap();
        replace(&mut tags, 3, 5, 1);
        assert_eq!((tags[0].start, tags[0].length), (2, 3));
        replace(&mut tags, 2, 5, 0);
        assert!(tags.is_empty());
    }
}
