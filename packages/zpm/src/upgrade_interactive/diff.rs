//! How a suggested range differs from the current one, for the interface to
//! color: by the size of the change for the plain versions, and by what got
//! added for the other ranges.

/// What a part of a suggested range is, compared to the current range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Unchanged,
    Modifier,
    Major,
    Minor,
    Patch,
    Prerelease,

    /// Added by a range that can't be compared part by part
    Added,
}

pub type Segments = Vec<(String, Tone)>;

/// A range split into the parts that tell the size of a change: its prefix
/// (a protocol, an alias), its modifier, the components of its version, and
/// its prerelease (each with the dot or the dash that precedes it).
fn split_version_range(range: &str) -> Option<(&str, [&str; 5])> {
    // `npm:other@^1.0.0`, `jsr:^1.0.0`, `builtin:^24.0.0`
    let selector_start = range.rfind(['@', ':'])
        .map_or(0, |index| index + 1);

    let (prefix, selector)
        = range.split_at(selector_start);

    let modifier_length = if selector.starts_with(">=") {
        2
    } else if selector.starts_with(['^', '~', '>']) {
        1
    } else {
        0
    };

    let (modifier, version)
        = selector.split_at(modifier_length);

    let (version, prerelease) = match version.find('-') {
        Some(index) => version.split_at(index),
        None => (version, ""),
    };

    if prerelease == "-" || prerelease.contains(char::is_whitespace) {
        return None;
    }

    let mut components
        = version.split('.');

    let (Some(major), Some(minor), Some(patch), None) = (components.next(), components.next(), components.next(), components.next()) else {
        return None;
    };

    let is_number = |component: &str| !component.is_empty() && component.bytes().all(|byte| byte.is_ascii_digit());

    if !is_number(major) || !is_number(minor) || !is_number(patch) {
        return None;
    }

    // The components keep the dot that precedes them, so that the color of
    // a change starts at that dot
    let minor_start
        = major.len();
    let patch_start
        = minor_start + 1 + minor.len();

    Some((prefix, [modifier, &version[..minor_start], &version[minor_start..patch_start], &version[patch_start..], prerelease]))
}

/// The parts of `to`, told apart by how they differ from `from`.
///
/// Between two versions with an optional modifier (`^1.2.3`, `~1.2.3`,
/// `1.2.3-rc.1`, behind the same protocol and alias), the first part that
/// changed gives its tone to the rest of the version: the modifier, the
/// major, the minor, the patch, or the prerelease. Other ranges are compared
/// word by word, and what `to` adds gets its own tone.
pub fn diff_ranges(from: &str, to: &str) -> Segments {
    if from == to {
        return vec![(to.to_string(), Tone::Unchanged)];
    }

    let (Some((from_prefix, from_parts)), Some((to_prefix, to_parts))) = (split_version_range(from), split_version_range(to)) else {
        return diff_words(from, to);
    };

    if from_prefix != to_prefix {
        return diff_words(from, to);
    }

    const TONES: [Tone; 5] = [Tone::Modifier, Tone::Major, Tone::Minor, Tone::Patch, Tone::Prerelease];

    let mut segments
        = Segments::new();

    if !to_prefix.is_empty() {
        segments.push((to_prefix.to_string(), Tone::Unchanged));
    }

    let mut tone
        = None;

    for ((from_part, to_part), part_tone) in from_parts.iter().zip(to_parts.iter()).zip(TONES) {
        if tone.is_none() && from_part != to_part {
            tone = Some(part_tone);
        }

        if !to_part.is_empty() {
            segments.push((to_part.to_string(), tone.unwrap_or(Tone::Unchanged)));
        }
    }

    merge(segments)
}

/// Words and the characters between them, so that `>=1.2.0 <2.0.0` and
/// `>=1.4.0 <2.0.0` only differ by the `4`.
fn tokenize(range: &str) -> Vec<&str> {
    let mut tokens
        = Vec::new();

    let mut start
        = 0;

    for (index, character) in range.char_indices() {
        if !character.is_alphanumeric() {
            if start < index {
                tokens.push(&range[start..index]);
            }

            tokens.push(&range[index..index + character.len_utf8()]);
            start = index + character.len_utf8();
        }
    }

    if start < range.len() {
        tokens.push(&range[start..]);
    }

    tokens
}

fn diff_words(from: &str, to: &str) -> Segments {
    let from_tokens
        = tokenize(from);
    let to_tokens
        = tokenize(to);

    let mut segments
        = Segments::new();

    for op in similar::capture_diff_slices(similar::Algorithm::Myers, &from_tokens, &to_tokens) {
        let (tag, _, to_range)
            = op.as_tag_tuple();

        let tone = match tag {
            similar::DiffTag::Equal => Tone::Unchanged,
            similar::DiffTag::Delete => continue,
            similar::DiffTag::Insert | similar::DiffTag::Replace => Tone::Added,
        };

        segments.push((to_tokens[to_range].concat(), tone));
    }

    merge(segments)
}

/// Joins the consecutive segments of the same tone.
fn merge(segments: Segments) -> Segments {
    let mut merged: Segments
        = Vec::new();

    for (text, tone) in segments {
        match merged.last_mut() {
            Some((last_text, last_tone)) if *last_tone == tone => last_text.push_str(&text),
            _ => merged.push((text, tone)),
        }
    }

    merged
}

#[cfg(test)]
mod tests {
    use super::{diff_ranges, Tone};

    fn segments(parts: &[(&str, Tone)]) -> Vec<(String, Tone)> {
        parts.iter().map(|(text, tone)| (text.to_string(), *tone)).collect()
    }

    #[test]
    fn colors_the_version_from_the_first_component_that_changed() {
        assert_eq!(diff_ranges("^1.2.3", "^2.0.0"), segments(&[("^", Tone::Unchanged), ("2.0.0", Tone::Major)]));
        assert_eq!(diff_ranges("^1.2.3", "^1.3.0"), segments(&[("^1", Tone::Unchanged), (".3.0", Tone::Minor)]));
        assert_eq!(diff_ranges("^1.2.3", "^1.2.4"), segments(&[("^1.2", Tone::Unchanged), (".4", Tone::Patch)]));
        assert_eq!(diff_ranges("1.2.3", "1.2.10"), segments(&[("1.2", Tone::Unchanged), (".10", Tone::Patch)]));
    }

    #[test]
    fn colors_the_prereleases() {
        assert_eq!(diff_ranges("^1.0.0-rc.1", "^1.0.0-rc.2"), segments(&[("^1.0.0", Tone::Unchanged), ("-rc.2", Tone::Prerelease)]));
        assert_eq!(diff_ranges("^1.0.0", "^1.1.0-beta.0"), segments(&[("^1", Tone::Unchanged), (".1.0-beta.0", Tone::Minor)]));
        assert_eq!(diff_ranges("^1.0.0-rc.1", "^2.0.0"), segments(&[("^", Tone::Unchanged), ("2.0.0", Tone::Major)]));
    }

    #[test]
    fn colors_a_change_of_modifier_as_such() {
        assert_eq!(diff_ranges("~1.2.3", "^1.2.3"), segments(&[("^1.2.3", Tone::Modifier)]));
        assert_eq!(diff_ranges("1.2.3", "^2.0.0"), segments(&[("^2.0.0", Tone::Modifier)]));
    }

    #[test]
    fn keeps_the_protocol_and_the_alias_out_of_the_change() {
        assert_eq!(diff_ranges("npm:other@^1.0.0", "npm:other@^2.0.0"), segments(&[("npm:other@^", Tone::Unchanged), ("2.0.0", Tone::Major)]));
        assert_eq!(diff_ranges("npm:@scope/other@~1.0.0", "npm:@scope/other@~1.0.1"), segments(&[("npm:@scope/other@~1.0", Tone::Unchanged), (".1", Tone::Patch)]));
        assert_eq!(diff_ranges("jsr:^1.0.0", "jsr:^1.1.0"), segments(&[("jsr:^1", Tone::Unchanged), (".1.0", Tone::Minor)]));
        assert_eq!(diff_ranges("builtin:^22.1.0", "builtin:^24.0.0"), segments(&[("builtin:^", Tone::Unchanged), ("24.0.0", Tone::Major)]));
    }

    #[test]
    fn compares_the_other_ranges_word_by_word() {
        assert_eq!(diff_ranges(">=1.2.0 <2.0.0", ">=1.4.0 <2.0.0"), segments(&[(">=1.", Tone::Unchanged), ("4", Tone::Added), (".0 <2.0.0", Tone::Unchanged)]));
        assert_eq!(diff_ranges("npm:other@^1.0.0", "^2.0.0"), segments(&[("^", Tone::Unchanged), ("2", Tone::Added), (".0.0", Tone::Unchanged)]));
        assert_eq!(diff_ranges("latest", "^2.0.0"), segments(&[("^2.0.0", Tone::Added)]));
    }

    #[test]
    fn leaves_identical_ranges_alone() {
        assert_eq!(diff_ranges("^1.2.3", "^1.2.3"), segments(&[("^1.2.3", Tone::Unchanged)]));
        assert_eq!(diff_ranges("latest", "latest"), segments(&[("latest", Tone::Unchanged)]));
    }
}
