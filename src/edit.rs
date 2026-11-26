//! Editing text: the cursor, the selection, and what keys do to them.

/// What is selected in a text, as byte offsets. The cursor is at `head`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Selection {
    /// Where selecting started.
    pub anchor: usize,
    /// Where the cursor is.
    pub head: usize,
}

impl Selection {
    /// Nothing selected, with the cursor at an offset.
    pub fn at(offset: usize) -> Self {
        Self {
            anchor: offset,
            head: offset,
        }
    }

    /// All of a text.
    pub fn all(text: &str) -> Self {
        Self {
            anchor: 0,
            head: text.len(),
        }
    }

    /// The start and the end.
    pub fn range(self) -> (usize, usize) {
        (self.anchor.min(self.head), self.anchor.max(self.head))
    }

    /// Whether nothing is selected.
    pub fn is_empty(self) -> bool {
        self.anchor == self.head
    }

    /// The same selection, moved to where characters of a text start.
    pub fn within(self, text: &str) -> Self {
        let fit = |offset: usize| {
            let mut offset = offset.min(text.len());
            while !text.is_char_boundary(offset) {
                offset -= 1;
            }
            offset
        };
        Self {
            anchor: fit(self.anchor),
            head: fit(self.head),
        }
    }
}

/// How far a key moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// One character.
    Character,
    /// One word.
    Word,
    /// To the edge of the line.
    Line,
    /// To the edge of the text.
    Text,
}

/// Something a key does to a text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Edit {
    /// Puts text in place of what is selected.
    Insert(String),
    /// Removes what is selected, or else a step from the cursor.
    Delete(Step, bool),
    /// Moves the cursor, forwards or backwards, selecting on the way or not.
    Move(Step, bool, bool),
    /// Moves the cursor a line down or up, selecting on the way or not.
    MoveLine(bool, bool),
    /// Selects everything.
    SelectAll,
    /// Takes back the last change.
    Undo,
    /// Makes the change that was taken back last again.
    Redo,
}

impl Edit {
    /// What scripts call it, where it changes the text.
    pub fn input_type(&self) -> Option<&'static str> {
        Some(match self {
            Self::Insert(text) if text == "\n" => "insertLineBreak",
            Self::Insert(_) => "insertText",
            Self::Delete(Step::Character, true) => "deleteContentForward",
            Self::Delete(Step::Character, false) => "deleteContentBackward",
            Self::Delete(Step::Word, true) => "deleteWordForward",
            Self::Delete(Step::Word, false) => "deleteWordBackward",
            Self::Delete(_, true) => "deleteSoftLineForward",
            Self::Delete(_, false) => "deleteSoftLineBackward",
            Self::Undo => "historyUndo",
            Self::Redo => "historyRedo",
            _ => return None,
        })
    }
}

/// The changes made to a text, to take back.
#[derive(Debug, Clone, Default)]
pub struct UndoStack {
    past: Vec<(String, Selection)>,
    future: Vec<(String, Selection)>,
    /// The text after the last change, with the cursor, and whether more of the same kind goes
    /// with it.
    last: Option<(String, Selection, bool)>,
}

/// The most changes that are kept.
const MAX_CHANGES: usize = 500;

impl UndoStack {
    /// Does an edit, by what is remembered where it has to. Like [`apply`], which it uses.
    pub fn apply(
        &mut self,
        text: &mut String,
        selection: Selection,
        edit: &Edit,
        line: impl Fn(usize, bool) -> Option<usize>,
    ) -> Selection {
        let before = (text.clone(), selection);
        let after = match self.peek(text, edit) {
            Some((old, at)) => {
                *text = old;
                at
            }
            None => apply(text, selection, edit, line),
        };
        self.note(before, edit, (text, after));
        after
    }

    /// What taking back or making again leads to, if there is something to.
    pub fn peek(&self, text: &str, edit: &Edit) -> Option<(String, Selection)> {
        // Where something else has changed the text, what is remembered is of another one.
        let same = self.last.as_ref().is_some_and(|last| last.0 == text);
        match edit {
            Edit::Undo if same => self.past.last().cloned(),
            Edit::Redo if same => self.future.last().cloned(),
            _ => None,
        }
    }

    /// Remembers that an edit has been made.
    pub fn note(
        &mut self,
        before: (String, Selection),
        edit: &Edit,
        (text, after): (&str, Selection),
    ) {
        if before.0 == text {
            return;
        }
        let known = self.last.take();
        match edit {
            Edit::Undo => {
                self.past.pop();
                self.future.push(before);
            }
            Edit::Redo => {
                self.future.pop();
                self.past.push(before);
            }
            _ => {
                self.future.clear();
                let same = known.as_ref().is_some_and(|known| known.0 == before.0);
                if !same {
                    self.past.clear();
                }
                // Typing and deleting go together up to the next word.
                let plain = match edit {
                    Edit::Insert(new) => new.chars().count() == 1 && before.1.is_empty(),
                    Edit::Delete(Step::Character, false) => before.1.is_empty(),
                    _ => false,
                };
                let grows = text.len() > before.0.len();
                let starts_word = match edit {
                    Edit::Insert(new) => {
                        let at = before.1.head.min(before.0.len());
                        let last = before.0.get(..at).and_then(|text| text.chars().next_back());
                        last.is_none_or(char::is_whitespace)
                            && !new.starts_with(char::is_whitespace)
                    }
                    _ => false,
                };
                let joins = plain
                    && !starts_word
                    && known.is_some_and(|(_, at, grew)| at == before.1 && grew == grows)
                    && !self.past.is_empty();
                if !joins {
                    self.past.push(before);
                }
                if self.past.len() > MAX_CHANGES {
                    self.past.remove(0);
                }
                self.last = Some((text.to_owned(), after, grows));
                return;
            }
        }
        self.last = Some((text.to_owned(), Selection::at(usize::MAX), false));
    }
}

/// Whether a character belongs to the one before it.
fn joins(c: char) -> bool {
    matches!(c as u32,
        0x300..=0x36F | 0x1AB0..=0x1AFF | 0x20D0..=0x20FF | 0xFE00..=0xFE0F | 0x200D
        | 0x1F3FB..=0x1F3FF | 0xE0020..=0xE007F)
}

/// The end of the character after an offset.
pub fn next(text: &str, offset: usize) -> usize {
    let mut chars = text[offset..].chars().peekable();
    let Some(mut last) = chars.next() else {
        return offset;
    };
    let mut end = offset + last.len_utf8();
    while let Some(&c) = chars.peek() {
        if !joins(c) && last != '\u{200D}' {
            break;
        }
        end += c.len_utf8();
        last = c;
        chars.next();
    }
    end
}

/// The start of the character before an offset.
pub fn previous(text: &str, offset: usize) -> usize {
    let mut start = 0;
    let mut at = 0;
    while at < offset {
        start = at;
        at = next(text, at);
    }
    start
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The word around an offset, or the run of spaces or of signs there.
pub fn word_at(text: &str, offset: usize) -> (usize, usize) {
    let kind = |c: char| (is_word(c), c.is_whitespace());
    let Some(here) = text[offset..]
        .chars()
        .next()
        .or_else(|| text.chars().next_back())
    else {
        return (0, 0);
    };
    let offset = match offset == text.len() {
        true => previous(text, offset),
        false => offset,
    };
    let start = text[..offset]
        .char_indices()
        .rev()
        .take_while(|&(_, c)| kind(c) == kind(here))
        .last()
        .map_or(offset, |(at, _)| at);
    let end = text[offset..]
        .char_indices()
        .find(|&(_, c)| kind(c) != kind(here))
        .map_or(text.len(), |(at, _)| offset + at);
    (start, end)
}

/// Where a step from an offset ends.
pub fn step(text: &str, offset: usize, step: Step, forwards: bool) -> usize {
    match (step, forwards) {
        (Step::Character, true) => next(text, offset),
        (Step::Character, false) => previous(text, offset),
        (Step::Word, true) => {
            let rest = &text[offset..];
            let start = rest.find(is_word).unwrap_or(rest.len());
            let end = rest[start..].find(|c| !is_word(c));
            end.map_or(text.len(), |end| offset + start + end)
        }
        (Step::Word, false) => {
            let before = text[..offset].trim_end_matches(|c| !is_word(c));
            before.trim_end_matches(is_word).len()
        }
        (Step::Line, true) => text[offset..]
            .find('\n')
            .map_or(text.len(), |end| offset + end),
        (Step::Line, false) => text[..offset].rfind('\n').map_or(0, |end| end + 1),
        (Step::Text, true) => text.len(),
        (Step::Text, false) => 0,
    }
}

/// Does an edit. `line` finds the place a line up or down, where that can be told.
pub fn apply(
    text: &mut String,
    selection: Selection,
    edit: &Edit,
    line: impl Fn(usize, bool) -> Option<usize>,
) -> Selection {
    let selection = selection.within(text);
    let (start, end) = selection.range();
    let moved = |head: usize, extend: bool| Selection {
        anchor: if extend { selection.anchor } else { head },
        head,
    };
    match edit {
        Edit::Insert(new) => {
            text.replace_range(start..end, new);
            Selection::at(start + new.len())
        }
        Edit::Delete(by, forwards) => {
            let (start, end) = match (selection.is_empty(), forwards) {
                (false, _) => (start, end),
                (true, true) => (end, step(text, end, *by, true)),
                (true, false) => (step(text, start, *by, false), start),
            };
            text.replace_range(start..end, "");
            Selection::at(start)
        }
        // Without extending it, a character's step only lets go of what is selected.
        Edit::Move(Step::Character, forwards, false) if !selection.is_empty() => {
            Selection::at(if *forwards { end } else { start })
        }
        Edit::Move(by, forwards, extend) => {
            moved(step(text, selection.head, *by, *forwards), *extend)
        }
        Edit::MoveLine(down, extend) => {
            let edge = if *down { text.len() } else { 0 };
            moved(line(selection.head, *down).unwrap_or(edge), *extend)
        }
        Edit::SelectAll => Selection::all(text),
        // These go by what is remembered, which is not kept here.
        Edit::Undo | Edit::Redo => selection,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(text: &str, selection: (usize, usize), edit: &Edit) -> (String, (usize, usize)) {
        let mut text = text.to_owned();
        let selection = Selection {
            anchor: selection.0,
            head: selection.1,
        };
        let after = apply(&mut text, selection, edit, |_, _| None);
        (text, (after.anchor, after.head))
    }

    #[test]
    fn typing_goes_where_the_cursor_is() {
        let insert = Edit::Insert("X".to_owned());
        assert_eq!(run("abc", (1, 1), &insert), ("aXbc".to_owned(), (2, 2)));
        assert_eq!(run("abc", (3, 1), &insert), ("aX".to_owned(), (2, 2)));
        assert_eq!(run("abc", (9, 9), &insert), ("abcX".to_owned(), (4, 4)));
    }

    #[test]
    fn deleting_takes_whole_characters_words_and_lines() {
        let delete = |step, forwards| Edit::Delete(step, forwards);
        let back = delete(Step::Character, false);
        assert_eq!(run("ab", (1, 1), &back), ("b".to_owned(), (0, 0)));
        assert_eq!(run("ab", (0, 0), &back), ("ab".to_owned(), (0, 0)));
        let family = "a\u{1F468}\u{200D}\u{1F469}";
        assert_eq!(run(family, (12, 12), &back), ("a".to_owned(), (1, 1)));
        let word = delete(Step::Word, false);
        assert_eq!(run("one two ", (8, 8), &word), ("one ".to_owned(), (4, 4)));
        let line = delete(Step::Line, false);
        assert_eq!(run("a\nbcd", (4, 4), &line), ("a\nd".to_owned(), (2, 2)));
        let forwards = delete(Step::Character, true);
        assert_eq!(run("abc", (1, 1), &forwards), ("ac".to_owned(), (1, 1)));
    }

    #[test]
    fn moving_lets_go_of_the_selection_or_extends_it() {
        let right = Edit::Move(Step::Character, true, false);
        assert_eq!(run("abcd", (1, 3), &right).1, (3, 3));
        let left = Edit::Move(Step::Character, false, false);
        assert_eq!(run("abcd", (1, 3), &left).1, (1, 1));
        let extend = Edit::Move(Step::Character, true, true);
        assert_eq!(run("abcd", (1, 2), &extend).1, (1, 3));
        let end = Edit::Move(Step::Text, true, false);
        assert_eq!(run("abcd", (0, 0), &end).1, (4, 4));
        assert_eq!(run("abcd", (2, 2), &Edit::MoveLine(false, false)).1, (0, 0));
        assert_eq!(run("abcd", (2, 2), &Edit::SelectAll).1, (0, 4));
    }

    #[test]
    fn changes_can_be_taken_back() {
        let mut history = UndoStack::default();
        let (mut text, mut at) = (String::new(), Selection::default());
        let mut run = |edit: Edit| {
            at = history.apply(&mut text, at, &edit, |_, _| None);
            (text.clone(), at.head)
        };
        for c in "one two".chars() {
            run(Edit::Insert(c.to_string()));
        }
        assert_eq!(run(Edit::Delete(Step::Character, false)).0, "one tw");
        assert_eq!(run(Edit::Undo), ("one two".to_owned(), 7));
        assert_eq!(run(Edit::Undo).0, "one ");
        assert_eq!(run(Edit::Undo).0, "");
        assert_eq!(run(Edit::Undo).0, "");
        assert_eq!(run(Edit::Redo).0, "one ");
        assert_eq!(run(Edit::Insert("X".to_owned())).0, "one X");
        assert_eq!(run(Edit::Redo).0, "one X");
        assert_eq!(run(Edit::Undo).0, "one ");
    }

    #[test]
    fn finds_words() {
        assert_eq!(word_at("one two", 5), (4, 7));
        assert_eq!(word_at("one two", 7), (4, 7));
        assert_eq!(word_at("a  b", 1), (1, 3));
        assert_eq!(word_at("", 0), (0, 0));
        assert_eq!(word_at("caf\u{e9}s!", 1), (0, 6));
        assert_eq!(step("one two", 0, Step::Word, true), 3);
        assert_eq!(step("one two", 7, Step::Word, false), 4);
    }
}
