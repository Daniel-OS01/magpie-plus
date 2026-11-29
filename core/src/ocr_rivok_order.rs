//! Logical reading order for the word boxes returned by Rivok's detector.

use super::Box2;

type Word = (Box2, String);

pub(super) fn reading_order(mut words: Vec<Word>) -> String {
    if words.is_empty() {
        return String::new();
    }
    let mut heights: Vec<_> = words.iter().map(|(b, _)| b.y1 - b.y0).collect();
    heights.sort_unstable();
    let height = heights[heights.len() / 2];
    words.sort_by_key(|(b, _)| center_y(b));

    // Compare against the first box on the line. Updating the reference with
    // each word would let a chain of staggered boxes bridge separate lines.
    let mut lines: Vec<Vec<Word>> = Vec::new();
    for word in words {
        match lines.last_mut() {
            Some(line) if same_line(&line[0].0, &word.0, height) => line.push(word),
            _ => lines.push(vec![word]),
        }
    }
    for line in &mut lines {
        line.sort_by_key(|(b, _)| b.x0);
    }

    let gap = height.saturating_mul(2);
    let mut output = Vec::new();
    let mut start = 0;
    while start < lines.len() {
        let block = &lines[start..];
        if let Some((count, cut)) = column_block(block, gap) {
            let (left, right): (Vec<_>, Vec<_>) = block[..count]
                .iter()
                .map(|line| line.split_at(line.partition_point(|(b, _)| b.x0 < cut)))
                .unzip();
            let rtl = is_rtl(block[..count].iter().flatten().map(|(_, text)| text.as_str()));
            let columns = if rtl { [right, left] } else { [left, right] };
            for column in columns {
                output.extend(column.into_iter().map(|line| logical_line(line, height)));
            }
            start += count;
        } else {
            output.push(logical_line(&lines[start], height));
            start += 1;
        }
    }
    output.join("\n")
}

fn center_y(b: &Box2) -> u32 {
    b.y0 + (b.y1 - b.y0) / 2
}

fn same_line(a: &Box2, b: &Box2, height: u32) -> bool {
    let overlap = a.y1.min(b.y1).saturating_sub(a.y0.max(b.y0));
    let shorter = (a.y1 - a.y0).min(b.y1 - b.y0);
    overlap >= shorter.div_ceil(2) && center_y(a).abs_diff(center_y(b)) <= height.div_ceil(2)
}

fn gutters(line: &[Word], gap: u32) -> impl Iterator<Item = (u32, u32)> + '_ {
    let mut right = line[0].0.x1;
    line[1..].iter().filter_map(move |(b, _)| {
        let from = right;
        right = right.max(b.x1);
        (b.x0.saturating_sub(from) > gap).then_some((from, b.x0))
    })
}

/// A gutter needs evidence on at least two consecutive lines. The shared
/// whitespace can move as word lengths vary. A heading that spans the gutter
/// ends the block, so its text stays between the columns above and below it.
fn column_block(lines: &[Vec<Word>], gap: u32) -> Option<(usize, u32)> {
    let mut best = None;
    for (mut left, mut right) in gutters(&lines[0], gap) {
        let mut count = 1;
        for line in &lines[1..] {
            let overlap = gutters(line, gap)
                .map(|(lo, hi)| (left.max(lo), right.min(hi)))
                .filter(|&(lo, hi)| lo < hi)
                .max_by_key(|&(lo, hi)| hi - lo);
            let Some((lo, hi)) = overlap else { break };
            left = lo;
            right = hi;
            count += 1;
        }
        let width = right - left;
        if count >= 2 && best.is_none_or(|(n, w, _)| (count, width) > (n, w)) {
            best = Some((count, width, left + width / 2));
        }
    }
    best.map(|(count, _, cut)| (count, cut))
}

fn hebrew(c: char) -> bool {
    matches!(c, '\u{05d0}'..='\u{05ea}')
}

pub(super) fn is_rtl<'a>(texts: impl Iterator<Item = &'a str>) -> bool {
    let (rtl, ltr) = texts.flat_map(str::chars).fold((0, 0), |(rtl, ltr), c| {
        if hebrew(c) {
            (rtl + 1, ltr)
        } else if c.is_alphabetic() {
            (rtl, ltr + 1)
        } else {
            (rtl, ltr)
        }
    });
    rtl > ltr
}

fn numeric_fragment(text: &str) -> bool {
    text.chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | ',' | ':' | '/' | '-' | '%' | '$' | '₪'))
}

fn logical_line(words: &[Word], height: u32) -> String {
    let rtl = is_rtl(words.iter().map(|(_, text)| text.as_str()));
    let mut runs: Vec<String> = Vec::new();
    let mut last = None;
    for (b, text) in words {
        let direction = is_rtl(std::iter::once(text.as_str()));
        // Join punctuation split out of a number only across tight gaps.
        let join_number = last.is_some_and(|(previous, right, previous_rtl): (&str, u32, bool)| {
            !direction && !previous_rtl && b.x0.saturating_sub(right) <= height / 3
                && numeric_fragment(previous) && numeric_fragment(text)
                && (previous.ends_with(|c: char| !c.is_ascii_digit()) || text.starts_with(|c: char| !c.is_ascii_digit()))
        });
        if let Some(run) = runs.last_mut().filter(|_| {
            direction != rtl && last.is_some_and(|(_, _, previous_rtl)| previous_rtl == direction)
        }) {
            if direction {
                run.insert(0, ' ');
                run.insert_str(0, text);
            } else {
                if !join_number {
                    run.push(' ');
                }
                run.push_str(text);
            }
        } else if join_number {
            runs.last_mut().expect("previous word has a run").push_str(text);
        } else {
            runs.push(text.clone());
        }
        last = Some((text.as_str(), b.x1, direction));
    }
    if rtl {
        runs.reverse();
    }
    runs.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(x: u32, y: u32, w: u32, text: &str) -> (Box2, String) {
        (Box2 { x0: x, y0: y, x1: x + w, y1: y + 20 }, text.into())
    }

    #[test]
    fn mixed_rtl_groups_keep_latin_words_and_split_ip_in_order() {
        let words = vec![
            word(275, 10, 70, "כתובת"),
            word(0, 10, 50, "חדשה"),
            word(215, 11, 45, "רשת"),
            word(50, 10, 39, "Local"),
            word(94, 10, 30, "IP"),
            word(131, 11, 35, "192"),
            word(167, 11, 3, "."),
            word(171, 11, 32, "168"),
        ];
        assert_eq!(reading_order(words), "כתובת רשת Local IP 192.168 חדשה");
    }

    #[test]
    fn ltr_line_keeps_hebrew_phrase_in_logical_order() {
        let words = vec![
            word(165, 4, 80, "example"),
            word(0, 4, 77, "Translate"),
            word(84, 5, 22, "לך"),
            word(112, 4, 45, "שלום"),
        ];
        assert_eq!(reading_order(words), "Translate שלום לך example");
    }

    #[test]
    fn rtl_columns_read_independently_after_spanning_heading() {
        let words = vec![
            word(0, 0, 348, "כותרת מסמך"),
            word(0, 30, 52, "שמאל"),
            word(54, 31, 60, "ראשון"),
            word(255, 30, 42, "ימין"),
            word(300, 30, 58, "ראשון"),
            word(230, 62, 48, "ימין"),
            word(286, 62, 68, "שני"),
            word(0, 62, 55, "שמאל"),
            word(64, 60, 47, "שני"),
        ];
        assert_eq!(reading_order(words), "כותרת מסמך\nראשון ימין\nשני ימין\nראשון שמאל\nשני שמאל");
    }

    #[test]
    fn a_single_centered_gap_keeps_one_line() {
        let words = vec![word(0, 0, 54, "Example"), word(130, 1, 52, "right")];
        assert_eq!(reading_order(words), "Example right");
    }
}
