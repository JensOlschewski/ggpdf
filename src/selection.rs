//! Keyboard cursor/motion model over one page's reading-order lines
//! (Port order item 3's motions, and the model item 4 "Selection UI"
//! will render). Ported from `visual.js`'s `move()`/`textObject()`; the
//! unit tests below are adapted directly from `visual.test.js`'s
//! data-driven cases, which is the behavioral oracle for this file.
//!
//! Scope of this port: single-page motions and text objects only. `j`/`k`
//! crossing a page boundary, the full `v`/`V` mark-and-yank interactive
//! loop, and numeric count-prefix dispatch (`input.rs` doesn't accumulate
//! counts yet) are not wired up — see `main.rs`'s `apply_action` for what
//! is and isn't connected to the live viewer yet.
//!
//! `text.rs`'s `position_chars` already ports `visual.js`'s `collect()`
//! synthetic-space insertion (a PDF whose content stream omits an
//! explicit space glyph between words no longer misjoins them by the
//! time characters reach this module).

use crate::text::{PositionedChar, Rect};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cursor {
    pub line: usize,
    pub character: usize,
}

#[derive(Debug, Clone)]
pub struct Line {
    pub chars: Vec<PositionedChar>,
}

impl Line {
    /// Bounding rect over every character on this line, or `None` for an
    /// empty line. Used by `text_object_paragraph`'s gap heuristic and by
    /// `main.rs` to position gutter line-number labels.
    pub fn rect(&self) -> Option<Rect> {
        let mut iter = self.chars.iter();
        let first = iter.next()?;
        let mut r = first.rect;
        for c in iter {
            r.left = r.left.min(c.rect.left);
            r.top = r.top.min(c.rect.top);
            r.right = r.right.max(c.rect.right);
            r.bottom = r.bottom.max(c.rect.bottom);
        }
        Some(r)
    }
}

/// Groups a page's raw reading-order characters into visual lines, using
/// the same heuristic as `visual.js`'s `collect()`: a character starts a
/// new line when it doesn't vertically overlap the current line's rect,
/// or when its left edge is well left of the last character seen (covers
/// PDFs whose extraction omits explicit line breaks). Relies on PDFium
/// already yielding characters in reading order (confirmed for the
/// multi-column gate fixture — see PLAN.md).
pub fn group_into_lines(chars: &[PositionedChar]) -> Vec<Line> {
    let mut lines: Vec<Line> = Vec::new();
    let mut current: Vec<PositionedChar> = Vec::new();
    let mut current_rect: Option<Rect> = None;
    let mut last_rect: Option<Rect> = None;

    for &c in chars {
        let starts_new = match (current_rect, last_rect) {
            (Some(cr), Some(lr)) => c.rect.top >= cr.bottom || c.rect.bottom <= cr.top || c.rect.left < lr.left - 2.0,
            _ => false,
        };
        if starts_new && !current.is_empty() {
            lines.push(Line { chars: std::mem::take(&mut current) });
            current_rect = None;
        }
        current_rect = Some(match current_rect {
            Some(mut r) => {
                r.left = r.left.min(c.rect.left);
                r.top = r.top.min(c.rect.top);
                r.right = r.right.max(c.rect.right);
                r.bottom = r.bottom.max(c.rect.bottom);
                r
            }
            None => c.rect,
        });
        last_rect = Some(c.rect);
        current.push(c);
    }
    if !current.is_empty() {
        lines.push(Line { chars: current });
    }
    lines
}

/// One merged bounding rect per line covered by the flat character range
/// `[start_flat, end_flat]` (inclusive both ends, indices into the same
/// flattened order `group_into_lines` consumed — i.e. `main.rs`'s
/// `cursor_idx`/`anchor_idx` space). For rendering a selection highlight:
/// filling each character's own rect individually leaves visible gaps
/// wherever a glyph's box is narrow or doesn't quite touch its neighbor
/// (most visibly at space characters, whose PDFium-reported bounds are
/// often degenerate/narrow) — merging each line's covered span into one
/// rect avoids that regardless of individual glyph box quirks.
pub fn selection_span_rects(lines: &[Line], start_flat: usize, end_flat: usize) -> Vec<Rect> {
    let mut rects = Vec::new();
    let mut offset = 0usize;
    for line in lines {
        let line_len = line.chars.len();
        if line_len == 0 {
            continue;
        }
        let line_start = offset;
        let line_last = line_start + line_len - 1;
        offset += line_len;
        if start_flat > line_last || end_flat < line_start {
            continue;
        }
        let from = start_flat.max(line_start) - line_start;
        let to = end_flat.min(line_last) - line_start;
        let mut r = line.chars[from].rect;
        for c in &line.chars[from + 1..=to] {
            r.left = r.left.min(c.rect.left);
            r.top = r.top.min(c.rect.top);
            r.right = r.right.max(c.rect.right);
            r.bottom = r.bottom.max(c.rect.bottom);
        }
        rects.push(r);
    }
    rects
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Column {
    Left,
    Right,
    /// Crosses the gutter between the columns (titles, wide figures).
    Full,
}

/// Geometry of a two-column page, derived from its lines. Relies on
/// PDFium yielding the left column before the right one.
#[derive(Debug, Clone, Copy)]
pub struct ColumnLayout {
    /// X of the gutter between the columns.
    gap: f32,
    left_bottom: f32,
    right_top: f32,
    right_left: f32,
}

impl ColumnLayout {
    /// Treats the midpoint of the page's text as the gutter. The page counts
    /// as two-column when at least three lines sit wholly on each side and
    /// together they make up at least half of all lines.
    pub fn detect(lines: &[Line]) -> Option<Self> {
        let rects: Vec<Rect> = lines.iter().filter_map(Line::rect).collect();
        let page_left = rects.iter().map(|r| r.left).min_by(f32::total_cmp)?;
        let page_right = rects.iter().map(|r| r.right).max_by(f32::total_cmp)?;
        let gap = (page_left + page_right) / 2.0;

        let left: Vec<&Rect> = rects.iter().filter(|r| r.right <= gap).collect();
        let right: Vec<&Rect> = rects.iter().filter(|r| r.left >= gap).collect();
        if left.len() < 3 || right.len() < 3 || (left.len() + right.len()) * 2 < rects.len() {
            return None;
        }
        Some(Self {
            gap,
            left_bottom: left.iter().map(|r| r.bottom).fold(f32::MIN, f32::max),
            right_top: right.iter().map(|r| r.top).fold(f32::MAX, f32::min),
            right_left: right.iter().map(|r| r.left).fold(f32::MAX, f32::min),
        })
    }

    /// The column a point at `x` falls in (never `Full`).
    pub fn column_at(&self, x: f32) -> Column {
        if x < self.gap { Column::Left } else { Column::Right }
    }

    pub fn column_of(&self, rect: Rect) -> Column {
        if rect.right <= self.gap {
            Column::Left
        } else if rect.left >= self.gap {
            Column::Right
        } else {
            Column::Full
        }
    }

    /// Whether `cur`, the first line of the right column's text, continues
    /// the paragraph that `prev` ends at the bottom of the left column:
    /// `prev` reaches the column bottom, `cur` sits at the column top and
    /// is not indented.
    fn continues_across(&self, prev: Rect, cur: Rect) -> bool {
        let height = prev.bottom - prev.top;
        prev.bottom >= self.left_bottom - height * 1.5 && cur.top <= self.right_top + height * 1.5 && cur.left - self.right_left <= height * 0.6
    }
}

/// Every `(start, end)` flat-index match of `query` in `chars` (`end`
/// inclusive) — directly comparable with the rest of the codebase's
/// existing flat per-page character indices (`cursor_idx`, `flat_index`,
/// `selection_span_rects`). Case-sensitive, matching Vim's own `/`/`?`
/// default (no `ignorecase`). Naive O(n*m) scan: fine for interactive
/// per-page searches, not meant for a huge corpus.
pub fn find_matches(chars: &[PositionedChar], query: &[char]) -> Vec<(usize, usize)> {
    if query.is_empty() || chars.len() < query.len() {
        return Vec::new();
    }
    (0..=chars.len() - query.len())
        .filter(|&start| (0..query.len()).all(|i| chars[start + i].ch == query[i]))
        .map(|start| (start, start + query.len() - 1))
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Motion {
    Left,
    Right,
    Up,
    Down,
    WordForward,
    WordBackward,
    WordEnd,
    BigWordForward,
    BigWordBackward,
    BigWordEnd,
    LineStart,
    LineFirstNonBlank,
    LineEnd,
}

/// Moves `cursor` by `motion`, repeated `count` times. `column` is the
/// sticky target column for `Up`/`Down` (read, not written, by vertical
/// motions — matches `visual.js`'s `this.column`); horizontal and word
/// motions update it to the new character position.
pub fn move_cursor(lines: &[Line], cursor: Cursor, motion: Motion, count: usize, column: &mut usize) -> Cursor {
    if lines.is_empty() || lines.get(cursor.line).is_none() {
        return cursor;
    }
    let count = count.max(1);
    let next = match motion {
        Motion::Left | Motion::Right => horizontal(lines, cursor, motion, count),
        Motion::Up | Motion::Down => vertical(lines, cursor, motion, count, *column),
        Motion::LineStart | Motion::LineFirstNonBlank | Motion::LineEnd => line_motion(lines, cursor, motion),
        _ => word_motion(lines, cursor, motion, count),
    };
    if !matches!(motion, Motion::Up | Motion::Down) {
        *column = next.character;
    }
    next
}

fn horizontal(lines: &[Line], cursor: Cursor, motion: Motion, count: usize) -> Cursor {
    let line = &lines[cursor.line];
    let delta = count as isize * if motion == Motion::Left { -1 } else { 1 };
    let max_idx = line.chars.len().saturating_sub(1) as isize;
    let character = (cursor.character as isize + delta).clamp(0, max_idx) as usize;
    Cursor { line: cursor.line, character }
}

fn vertical(lines: &[Line], cursor: Cursor, motion: Motion, count: usize, column: usize) -> Cursor {
    let direction: isize = if motion == Motion::Down { 1 } else { -1 };
    let max_line = lines.len() - 1;
    let line = (cursor.line as isize + direction * count as isize).clamp(0, max_line as isize) as usize;
    let max_char = lines[line].chars.len().saturating_sub(1);
    Cursor { line, character: column.min(max_char) }
}

fn line_motion(lines: &[Line], cursor: Cursor, motion: Motion) -> Cursor {
    let line = &lines[cursor.line];
    let character = match motion {
        Motion::LineStart => 0,
        Motion::LineEnd => line.chars.len().saturating_sub(1),
        Motion::LineFirstNonBlank => line.chars.iter().position(|c| !c.ch.is_whitespace()).unwrap_or(0),
        _ => unreachable!(),
    };
    Cursor { line: cursor.line, character }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CharType {
    Space,
    Word,
    Punct,
}

fn char_type(ch: char, big_word: bool) -> CharType {
    if ch.is_whitespace() {
        CharType::Space
    } else if big_word || ch.is_alphanumeric() || ch == '_' {
        CharType::Word
    } else {
        CharType::Punct
    }
}

fn word_motion(lines: &[Line], cursor: Cursor, motion: Motion, count: usize) -> Cursor {
    let big = matches!(motion, Motion::BigWordForward | Motion::BigWordBackward | Motion::BigWordEnd);
    let positions: Vec<(usize, usize, CharType)> = lines
        .iter()
        .enumerate()
        .flat_map(|(li, line)| line.chars.iter().enumerate().map(move |(ci, c)| (li, ci, char_type(c.ch, big))))
        .collect();

    let Some(current) = positions.iter().position(|&(l, c, _)| l == cursor.line && c == cursor.character) else {
        return cursor;
    };

    let mut index = current;
    for _ in 0..count {
        let before = index;
        match motion {
            Motion::WordForward | Motion::BigWordForward => {
                let ty = positions[index].2;
                if ty != CharType::Space {
                    while index + 1 < positions.len() && positions[index + 1].0 == positions[index].0 && positions[index + 1].2 == ty {
                        index += 1;
                    }
                }
                index += 1;
                while index < positions.len() && positions[index].2 == CharType::Space {
                    index += 1;
                }
                if index == positions.len() {
                    index = before;
                }
            }
            Motion::WordBackward | Motion::BigWordBackward => {
                index = index.saturating_sub(1);
                while index > 0 && positions[index].2 == CharType::Space {
                    index -= 1;
                }
                let ty = positions[index].2;
                while index > 0 && positions[index - 1].0 == positions[index].0 && positions[index - 1].2 == ty {
                    index -= 1;
                }
            }
            Motion::WordEnd | Motion::BigWordEnd => {
                let ty = positions[index].2;
                if ty == CharType::Space {
                    while index + 1 < positions.len() && positions[index].2 == CharType::Space {
                        index += 1;
                    }
                } else if index + 1 < positions.len() && (positions[index + 1].2 != ty || positions[index + 1].0 != positions[index].0) {
                    index += 1;
                    while index + 1 < positions.len() && positions[index].2 == CharType::Space {
                        index += 1;
                    }
                }
                let word = positions[index].2;
                while index + 1 < positions.len() && positions[index + 1].0 == positions[index].0 && positions[index + 1].2 == word {
                    index += 1;
                }
            }
            _ => unreachable!(),
        }
        if index == before {
            break;
        }
    }

    let (line, character, _) = positions[index];
    Cursor { line, character }
}

/// The character nearest to the point `(x, y)` (page render space): the
/// closest line by vertical distance, then the closest character on it by
/// horizontal distance.
///
/// On a two-column page only lines in the clicked column (and full-width
/// lines) compete, so a click never lands in the neighbouring column.
pub fn nearest_cursor(lines: &[Line], x: f32, y: f32) -> Option<Cursor> {
    let gap = |lo: f32, hi: f32, v: f32| (v - v.clamp(lo, hi)).abs();
    let columns = ColumnLayout::detect(lines);
    let clicked = columns.as_ref().map(|layout| layout.column_at(x));
    let (line, _) = lines
        .iter()
        .enumerate()
        .filter_map(|(i, l)| l.rect().map(|r| (i, r)))
        .filter(|&(_, r)| match (&columns, clicked) {
            (Some(layout), Some(column)) => matches!(layout.column_of(r), Column::Full) || layout.column_of(r) == column,
            _ => true,
        })
        .map(|(i, r)| (i, gap(r.top, r.bottom, y)))
        .min_by(|a, b| a.1.total_cmp(&b.1))?;
    let (character, _) = lines[line]
        .chars
        .iter()
        .enumerate()
        .map(|(i, c)| (i, gap(c.rect.left, c.rect.right, x)))
        .min_by(|a, b| a.1.total_cmp(&b.1))?;
    Some(Cursor { line, character })
}

/// Lower-median vertical gap between consecutive lines that flow downward: the
/// page's normal leading, which a paragraph gap must clearly exceed.
fn typical_line_gap(lines: &[Line]) -> f32 {
    let mut gaps: Vec<f32> = lines
        .windows(2)
        .filter_map(|w| Some(w[1].rect()?.top - w[0].rect()?.bottom))
        .filter(|&gap| gap >= 0.0)
        .collect();
    gaps.sort_by(f32::total_cmp);
    gaps.get(gaps.len().saturating_sub(1) / 2).copied().unwrap_or(0.0)
}

fn starts_paragraph(lines: &[Line], index: usize, columns: Option<&ColumnLayout>, line_gap: f32) -> bool {
    if index == 0 {
        return true;
    }
    let (Some(prev), Some(cur)) = (lines[index - 1].rect(), lines[index].rect()) else {
        return true;
    };
    if let Some(layout) = columns
        && layout.column_of(prev) == Column::Left
        && layout.column_of(cur) == Column::Right
    {
        return !layout.continues_across(prev, cur);
    }
    let height = prev.bottom - prev.top;
    cur.top < prev.top || cur.top - prev.bottom > height * 0.4 + line_gap.min(height * 0.5) * 0.6 || cur.left - prev.left > height * 0.6
}

/// `is`/`ip` in `visual.js`'s terms. Returns the inclusive `(start, end)`
/// bounds of the text object containing `cursor`, or `None` if the page
/// has no text to select (only possible for `sentence`).
pub fn text_object_paragraph(lines: &[Line], cursor: Cursor) -> (Cursor, Cursor) {
    let columns = ColumnLayout::detect(lines);
    let line_gap = typical_line_gap(lines);
    let mut first = cursor.line;
    let mut last = cursor.line;
    while first > 0 && !starts_paragraph(lines, first, columns.as_ref(), line_gap) {
        first -= 1;
    }
    while last + 1 < lines.len() && !starts_paragraph(lines, last + 1, columns.as_ref(), line_gap) {
        last += 1;
    }
    let last_char = lines[last].chars.len().saturating_sub(1);
    (Cursor { line: first, character: 0 }, Cursor { line: last, character: last_char })
}

struct SentenceEntry {
    start: usize,
    end: usize,
    position: Cursor,
    is_whitespace: bool,
}

/// UAX #29 sentence boundaries, plus common honorifics that Unicode's
/// locale-independent rules deliberately split (e.g. "Dr. Smith").
/// Offsets are Unicode scalar indices, not UTF-8 bytes: `SentenceEntry`
/// and the PDF character cursor use that same index space.
fn split_sentences(text: &str) -> Vec<(usize, usize)> {
    let mut bounds: Vec<(usize, usize)> = Vec::new();
    let mut char_end = 0;
    let mut byte_end = 0;
    for segment in text.split_sentence_bounds() {
        let byte_start = byte_end;
        byte_end += segment.len();
        let char_start = char_end;
        char_end += segment.chars().count();
        if let Some((_, end)) = bounds.last_mut() {
            let previous = text[..byte_start].trim_end();
            let word = previous.trim_end_matches('.').rsplit(|c: char| !c.is_alphabetic()).next().unwrap_or("");
            if previous.ends_with('.')
                && !text[..byte_start].trim_end_matches(|c: char| c.is_whitespace() && c != '\u{2029}').ends_with('\u{2029}')
                && !segment.starts_with('\u{2029}')
                && ["mr", "mrs", "ms", "dr", "prof", "sr", "jr", "st"].iter().any(|title| word.eq_ignore_ascii_case(title))
            {
                *end = char_end;
                continue;
            }
        }
        bounds.push((char_start, char_end));
    }
    bounds
}

pub fn text_object_sentence(lines: &[Line], cursor: Cursor) -> Option<(Cursor, Cursor)> {
    let mut text_len = 0usize;
    let mut entries: Vec<SentenceEntry> = Vec::new();
    let mut full_text = String::new();
    let mut cursor_offset = 0usize;
    let columns = ColumnLayout::detect(lines);
    let line_gap = typical_line_gap(lines);

    for (li, line) in lines.iter().enumerate() {
        if li != 0 {
            // Unicode's paragraph separator forces a sentence boundary;
            // ordinary wrapped visual lines must continue as prose.
            full_text.push(if starts_paragraph(lines, li, columns.as_ref(), line_gap) { '\u{2029}' } else { ' ' });
            text_len += 1;
        }
        for (ci, c) in line.chars.iter().enumerate() {
            if li == cursor.line && ci == cursor.character {
                cursor_offset = text_len;
            }
            entries.push(SentenceEntry {
                start: text_len,
                end: text_len + 1,
                position: Cursor { line: li, character: ci },
                is_whitespace: c.ch.is_whitespace(),
            });
            // PDF text often ends a visual line with "\r\n"; Unicode treats
            // those as sentence separators, which cut wrapped sentences.
            // Only `starts_paragraph` may force a boundary.
            full_text.push(if matches!(c.ch, '\r' | '\n') { ' ' } else { c.ch });
            text_len += 1;
        }
    }

    let segments = split_sentences(&full_text);
    let &(seg_start, seg_end) = segments
        .iter()
        .find(|&&(s, e)| cursor_offset >= s && cursor_offset < e)
        .or_else(|| segments.last())?;

    let members: Vec<&SentenceEntry> = entries.iter().filter(|e| e.start < seg_end && e.end > seg_start && !e.is_whitespace).collect();

    let first = members.first()?;
    let last = members.last()?;
    Some((first.position, last.position))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::Rect;

    fn char_at(ch: char, left: f32, top: f32, width: f32, height: f32) -> PositionedChar {
        PositionedChar { ch, rect: Rect { left, top, right: left + width, bottom: top + height } }
    }

    /// Builds lines the way the JS test helper's `viewer()` does: one
    /// line per string, each line 10px tall at `index * 12`, with an
    /// extra 15px gap for any index in `breaks` (simulating a paragraph
    /// break).
    fn lines_from(texts: &[&str], breaks: &[usize]) -> Vec<Line> {
        texts
            .iter()
            .enumerate()
            .map(|(index, text)| {
                let top = (index * 12) as f32 + if breaks.contains(&index) { 15.0 } else { 0.0 };
                let chars: Vec<PositionedChar> = text
                    .chars()
                    .enumerate()
                    .map(|(i, ch)| char_at(ch, i as f32, top, 1.0, 10.0))
                    .collect();
                Line { chars }
            })
            .collect()
    }

    fn selected_text(lines: &[Line], start: Cursor, end: Cursor) -> String {
        let (start, end) = if (start.line, start.character) <= (end.line, end.character) { (start, end) } else { (end, start) };
        let mut out = Vec::new();
        for li in start.line..=end.line {
            let line = &lines[li];
            let from = if li == start.line { start.character } else { 0 };
            let to = if li == end.line { end.character + 1 } else { line.chars.len() };
            out.push(line.chars[from..to].iter().map(|c| c.ch).collect::<String>());
        }
        out.join("\n")
    }

    #[test]
    fn sentence_spans_lines_that_end_with_crlf() {
        let lines = lines_from(&["The quick brown\r\n", "fox jumps over.\r\n"], &[]);
        let (s, e) = text_object_sentence(&lines, Cursor { line: 1, character: 2 }).unwrap();
        assert_eq!(s.line, 0);
        assert_eq!(e.line, 1);
    }

    #[test]
    fn nearest_cursor_picks_line_by_y_then_character_by_x() {
        let lines = lines_from(&["abcd", "efgh"], &[]);
        // Lines are 10px tall at y = 0 and 12; chars are laid out by `lines_from`.
        let second = nearest_cursor(&lines, 0.0, 14.0).unwrap();
        assert_eq!(second.line, 1);
        assert_eq!(second.character, 0);
        let far_right = nearest_cursor(&lines, 1000.0, 1.0).unwrap();
        assert_eq!(far_right, Cursor { line: 0, character: 3 });
    }

    #[test]
    fn sentence_text_object_spans_lines_and_stops_before_next_sentence() {
        let lines = lines_from(&["First sentence", "continues. Second one."], &[]);
        let (start, end) = text_object_sentence(&lines, Cursor { line: 1, character: 3 }).unwrap();
        assert_eq!(selected_text(&lines, start, end), "First sentence\ncontinues.");

        let (start, end) = text_object_sentence(&lines, Cursor { line: 1, character: 18 }).unwrap();
        assert_eq!(selected_text(&lines, start, end), "Second one.");
    }

    #[test]
    fn sentence_text_object_keeps_titles_with_their_names() {
        let lines = lines_from(&["Dr. Smith arrived. Next sentence."], &[]);
        let (start, end) = text_object_sentence(&lines, Cursor { line: 0, character: 1 }).unwrap();
        assert_eq!(selected_text(&lines, start, end), "Dr. Smith arrived.");
        let (start, end) = text_object_sentence(&lines, Cursor { line: 0, character: 5 }).unwrap();
        assert_eq!(selected_text(&lines, start, end), "Dr. Smith arrived.");
        let (start, end) = text_object_sentence(&lines, Cursor { line: 0, character: 20 }).unwrap();
        assert_eq!(selected_text(&lines, start, end), "Next sentence.");
    }

    #[test]
    fn unicode_sentence_bounds_keep_character_offsets() {
        let text = "你好。🙂 Dr. Smith left! Voilà?";
        let bounds = split_sentences(text);
        let chars: Vec<char> = text.chars().collect();
        let sentences: Vec<String> = bounds.iter().map(|&(start, end)| chars[start..end].iter().collect()).collect();
        assert_eq!(sentences.concat(), text);
        assert_eq!(sentences, ["你好。", "🙂 Dr. Smith left! ", "Voilà?"]);
        let lines = lines_from(&[text], &[]);
        let (start, end) = text_object_sentence(&lines, Cursor { line: 0, character: 8 }).unwrap();
        assert_eq!(selected_text(&lines, start, end), "🙂 Dr. Smith left!");
    }

    #[test]
    fn sentence_text_object_stops_at_paragraph_break_without_punctuation() {
        let lines = lines_from(&["First paragraph", "continued", "Another paragraph"], &[2]);
        let (start, end) = text_object_sentence(&lines, Cursor { line: 0, character: 1 }).unwrap();
        assert_eq!(selected_text(&lines, start, end), "First paragraph\ncontinued");
        let (start, end) = text_object_sentence(&lines, Cursor { line: 2, character: 1 }).unwrap();
        assert_eq!(selected_text(&lines, start, end), "Another paragraph");
    }

    #[test]
    fn paragraph_break_is_not_merged_after_a_title() {
        let lines = lines_from(&["I met Dr.", "A new paragraph."], &[1]);
        let (start, end) = text_object_sentence(&lines, Cursor { line: 1, character: 1 }).unwrap();
        assert_eq!(selected_text(&lines, start, end), "A new paragraph.");
    }

    /// Two columns of `rows` lines each (left at x 0..9, right at x 20..29),
    /// reading order left column first, rows 12px apart.
    fn two_column_lines(rows: usize) -> Vec<Line> {
        let line_at = |left: f32, row: usize| Line {
            chars: (0..10).map(|i| char_at('a', left + i as f32, (row * 12) as f32, 1.0, 10.0)).collect(),
        };
        let column = |left: f32| (0..rows).map(move |row| line_at(left, row));
        column(0.0).chain(column(20.0)).collect()
    }

    #[test]
    fn column_layout_needs_text_on_both_sides() {
        assert!(ColumnLayout::detect(&two_column_lines(5)).is_some());
        assert!(ColumnLayout::detect(&lines_from(&["abcd", "efgh", "ijkl", "mnop"], &[])).is_none());
    }

    #[test]
    fn paragraph_text_object_joins_across_the_column_break() {
        let lines = two_column_lines(5);
        let (start, end) = text_object_paragraph(&lines, Cursor { line: 2, character: 0 });
        assert_eq!((start.line, end.line), (0, 9));
    }

    #[test]
    fn paragraph_text_object_stops_at_an_indented_column_top() {
        let mut lines = two_column_lines(5);
        for c in &mut lines[5].chars {
            c.rect.left += 10.0;
            c.rect.right += 10.0;
        }
        let (start, end) = text_object_paragraph(&lines, Cursor { line: 2, character: 0 });
        assert_eq!((start.line, end.line), (0, 4));
    }

    #[test]
    fn nearest_cursor_stays_in_the_clicked_column() {
        let lines = two_column_lines(5);
        // Right of the gutter, level with row 1: must not pick the left column's row 1.
        assert_eq!(nearest_cursor(&lines, 25.0, 13.0).unwrap().line, 6);
        assert_eq!(nearest_cursor(&lines, 3.0, 13.0).unwrap().line, 1);
    }

    #[test]
    fn paragraph_text_object_uses_line_gap_and_stays_on_cursor_line_group() {
        let lines = lines_from(&["First line", "still first", "Next paragraph"], &[2]);
        let (start, end) = text_object_paragraph(&lines, Cursor { line: 1, character: 0 });
        assert_eq!((start.line, end.line), (0, 1));

        let (start, end) = text_object_paragraph(&lines, Cursor { line: 2, character: 0 });
        assert_eq!((start.line, end.line), (2, 2));
    }

    #[test]
    fn paragraph_text_object_tolerates_loose_leading() {
        // Mirrors a real letter: 10.4pt lines, 4.6pt leading, 21pt paragraph pitch.
        let line = |top: f32| Line { chars: (0..10).map(|i| char_at('a', i as f32, top, 1.0, 10.4)).collect() };
        let tops = [0.0, 15.0, 30.0, 45.0, 66.0, 81.0];
        let lines: Vec<Line> = tops.iter().map(|&t| line(t)).collect();
        let (start, end) = text_object_paragraph(&lines, Cursor { line: 1, character: 0 });
        assert_eq!((start.line, end.line), (0, 3));
        let (start, end) = text_object_paragraph(&lines, Cursor { line: 5, character: 0 });
        assert_eq!((start.line, end.line), (4, 5));
    }

    #[test]
    fn word_motions_cross_lines_and_distinguish_punctuation() {
        let lines = lines_from(&["one, two", "three"], &[]);
        let mut column = 0;
        let cursor = Cursor { line: 0, character: 0 };

        let cursor = move_cursor(&lines, cursor, Motion::WordForward, 1, &mut column);
        assert_eq!((cursor.line, cursor.character), (0, 3)); // ","
        let cursor = move_cursor(&lines, cursor, Motion::WordForward, 1, &mut column);
        assert_eq!((cursor.line, cursor.character), (0, 5)); // "two"
        let cursor = move_cursor(&lines, cursor, Motion::WordEnd, 1, &mut column);
        assert_eq!(cursor.character, 7); // end of "two"
        let cursor = move_cursor(&lines, cursor, Motion::WordForward, 1, &mut column);
        assert_eq!((cursor.line, cursor.character), (1, 0)); // "three"
        let cursor = move_cursor(&lines, cursor, Motion::WordBackward, 1, &mut column);
        assert_eq!((cursor.line, cursor.character), (0, 5));
    }

    #[test]
    fn counted_word_and_big_word_motions_handle_punctuation_differently() {
        let lines = lines_from(&["one,two three", "four-five six"], &[]);
        let mut column = 0;
        let cursor = Cursor { line: 0, character: 0 };

        let cursor = move_cursor(&lines, cursor, Motion::WordForward, 2, &mut column);
        assert_eq!(cursor.character, 4); // "two"
        let cursor = move_cursor(&lines, cursor, Motion::BigWordBackward, 1, &mut column);
        assert_eq!(cursor.character, 0); // "one,two"
        let cursor = move_cursor(&lines, cursor, Motion::BigWordForward, 2, &mut column);
        assert_eq!((cursor.line, cursor.character), (1, 0));
        let cursor = move_cursor(&lines, cursor, Motion::BigWordEnd, 1, &mut column);
        assert_eq!(cursor.character, 8); // end of "four-five"
        let cursor = move_cursor(&lines, cursor, Motion::WordBackward, 4, &mut column);
        assert_eq!((cursor.line, cursor.character), (0, 8)); // "three"
    }

    #[test]
    fn counted_horizontal_motions_clamp_and_caret_finds_first_nonblank() {
        let lines = lines_from(&["  hello"], &[]);
        let mut column = 0;
        let cursor = Cursor { line: 0, character: 0 };

        let cursor = move_cursor(&lines, cursor, Motion::LineFirstNonBlank, 1, &mut column);
        assert_eq!(cursor.character, 2);
        let cursor = move_cursor(&lines, cursor, Motion::Right, 9, &mut column);
        assert_eq!(cursor.character, 6); // clamped to last character
        let cursor = move_cursor(&lines, cursor, Motion::Left, 3, &mut column);
        assert_eq!(cursor.character, 3);
    }

    #[test]
    fn counted_line_motions_move_cursor_and_preserve_sticky_column() {
        let lines = lines_from(&["abc", "d", "ef", "ghi", "jkl"], &[]);
        let mut column = 2;
        let cursor = Cursor { line: 0, character: 2 };

        let cursor = move_cursor(&lines, cursor, Motion::Down, 3, &mut column);
        assert_eq!((cursor.line, cursor.character), (3, 2));
        let cursor = move_cursor(&lines, cursor, Motion::Up, 2, &mut column);
        // line 1 ("d") only has 1 character, so the sticky column (2)
        // clamps to its last character (0) without changing `column`.
        assert_eq!((cursor.line, cursor.character), (1, 0));
        assert_eq!(column, 2, "vertical motion must not overwrite the sticky column");

        let cursor = move_cursor(&lines, cursor, Motion::LineStart, 1, &mut column);
        assert_eq!(cursor.character, 0);
        assert_eq!(column, 0, "horizontal/line motion should update the sticky column");
    }

    #[test]
    fn selection_span_rects_merges_a_line_into_one_continuous_rect() {
        // Regression check: filling each character's own (possibly
        // narrow/degenerate, especially for spaces) rect individually
        // left visible gaps in the highlight between words (found live:
        // "visual selection has gaps between the words").
        let lines = lines_from(&["one two"], &[]);
        // "one" = 0..=2, " " = 3, "two" = 4..=6 — select across the space.
        let rects = selection_span_rects(&lines, 0, 6);
        assert_eq!(rects.len(), 1, "a single line's selection should merge into one rect");
        let r = rects[0];
        assert_eq!(r.left, 0.0, "should start at the first selected char's left edge");
        assert_eq!(r.right, 7.0, "should end at the last selected char's right edge, with no gap at the space");
    }

    #[test]
    fn selection_span_rects_produces_one_rect_per_covered_line() {
        let lines = lines_from(&["abc", "def", "ghi"], &[]);
        // Flat indices: "abc"=0..=2, "def"=3..=5, "ghi"=6..=8. Select
        // from the middle of line 0 through the middle of line 2.
        let rects = selection_span_rects(&lines, 1, 7);
        assert_eq!(rects.len(), 3, "should emit one merged rect per covered line, not per character");
    }

    #[test]
    fn group_into_lines_splits_on_vertical_gap() {
        let chars = vec![
            char_at('a', 0.0, 0.0, 5.0, 10.0),
            char_at('b', 5.0, 0.0, 5.0, 10.0),
            char_at('c', 0.0, 12.0, 5.0, 10.0),
        ];
        let lines = group_into_lines(&chars);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].chars.len(), 2);
        assert_eq!(lines[1].chars.len(), 1);
    }

    #[test]
    fn group_into_lines_splits_on_leftward_jump_without_vertical_gap() {
        // Same vertical band, but the third char restarts far to the
        // left: a second column on the same text-row band.
        let chars = vec![
            char_at('a', 0.0, 0.0, 5.0, 10.0),
            char_at('b', 5.0, 0.0, 5.0, 10.0),
            char_at('c', 0.0, 2.0, 5.0, 10.0),
        ];
        let lines = group_into_lines(&chars);
        assert_eq!(lines.len(), 2);
    }

    fn chars_from(text: &str) -> Vec<PositionedChar> {
        text.chars().enumerate().map(|(i, ch)| char_at(ch, i as f32, 0.0, 1.0, 10.0)).collect()
    }

    #[test]
    fn find_matches_finds_every_non_overlapping_and_overlapping_occurrence() {
        // "aa" in "banana" overlaps nowhere, but "ana" in "banana" does
        // (indices 1 and 3) — a naive scan should report both starts,
        // not skip past a match the way a replace-as-you-go scan would.
        let chars = chars_from("banana");
        assert_eq!(find_matches(&chars, &['a', 'n', 'a']), vec![(1, 3), (3, 5)]);
    }

    #[test]
    fn find_matches_is_case_sensitive_like_vims_default() {
        let chars = chars_from("Banana");
        assert_eq!(find_matches(&chars, &['b', 'a']), Vec::<(usize, usize)>::new());
        assert_eq!(find_matches(&chars, &['B', 'a']), vec![(0, 1)]);
    }

    #[test]
    fn find_matches_handles_empty_query_and_query_longer_than_text() {
        let chars = chars_from("hi");
        assert_eq!(find_matches(&chars, &[]), Vec::<(usize, usize)>::new());
        assert_eq!(find_matches(&chars, &['h', 'i', '!']), Vec::<(usize, usize)>::new());
    }
}
