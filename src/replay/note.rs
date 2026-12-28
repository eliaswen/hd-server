//! What replay could not apply cleanly, in a form that can be counted.
use super::TurnCommand;
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoteKind {
    /// The whole turn was already applied, so it was ignored.
    Duplicate,
    /// The server knows the command but refused it; its effects were rolled back.
    Rejected,
    /// The command was applied, but not all of its effects are known.
    Partial,
    /// The server does not implement the command here.
    Unsupported,
    /// Part of the turn could not be decoded.
    Undecodable,
    /// Time-based simulation failed; no command is at fault.
    Simulation,
}

impl NoteKind {
    /// The name telemetry reports.
    pub fn name(self) -> &'static str {
        match self {
            Self::Duplicate => "duplicate",
            Self::Rejected => "rejected",
            Self::Partial => "partial",
            Self::Unsupported => "unsupported",
            Self::Undecodable => "undecodable",
            Self::Simulation => "simulation",
        }
    }
}

/// The command a note is about.
#[derive(Clone, Copy, Debug)]
struct Source {
    index: usize,
    command_type: u32,
    meaning: &'static str,
}

/// One problem met while replaying a turn. `message` may hold values from the
/// player's farm; the kind and command type never do.
#[derive(Clone, Debug)]
pub struct ReplayNote {
    pub kind: NoteKind,
    command: Option<Source>,
    message: String,
}

impl ReplayNote {
    /// A note about the turn as a whole.
    pub(super) fn turn(kind: NoteKind, message: impl Into<String>) -> Self {
        Self { kind, command: None, message: message.into() }
    }

    pub(super) fn duplicate() -> Self {
        Self::turn(NoteKind::Duplicate, "duplicate turn ignored")
    }

    pub(super) fn simulation(message: impl Into<String>) -> Self {
        Self::turn(NoteKind::Simulation, message)
    }

    pub(super) fn command(kind: NoteKind, index: usize, command: &TurnCommand, message: impl Into<String>) -> Self {
        let source = Source { index, command_type: command.command_type(), meaning: command.meaning() };
        Self { kind, command: Some(source), message: message.into() }
    }

    /// The type of the command the note is about, if any.
    pub fn command_type(&self) -> Option<u32> {
        self.command.map(|source| source.command_type)
    }

    /// A command whose effects were rolled back because of `error`.
    pub(super) fn failed(index: usize, command: &TurnCommand, error: &anyhow::Error) -> Self {
        let kind = if error.is::<Unsupported>() { NoteKind::Unsupported } else { NoteKind::Rejected };
        Self::command(kind, index, command, format!("{error:#}"))
    }
}

impl fmt::Display for ReplayNote {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(Source { index, command_type, meaning }) = self.command {
            write!(f, "command_index={index} type={command_type} ({meaning}): ")?;
        }
        f.write_str(&self.message)
    }
}

/// Error for a command that is not implemented, as opposed to refused.
#[derive(Debug)]
pub(super) struct Unsupported(pub(super) &'static str);

impl fmt::Display for Unsupported {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for Unsupported {}

/// Lets tests compare notes by their text.
#[cfg(test)]
impl ReplayNote {
    pub(crate) fn contains(&self, text: &str) -> bool {
        self.to_string().contains(text)
    }
}

#[cfg(test)]
impl PartialEq<&str> for ReplayNote {
    fn eq(&self, text: &&str) -> bool {
        self.command.is_none() && self.message == *text
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Replay, tests::turn};
    use super::*;
    use crate::protocol::messages::EndClientTurn;

    fn kinds(notes: &[ReplayNote]) -> Vec<(NoteKind, Option<u32>)> {
        notes.iter().map(|note| (note.kind, note.command.map(|source| source.command_type))).collect()
    }

    #[test]
    fn notes_tell_refused_unimplemented_and_repeated_commands_apart() {
        let mut home = crate::game::starter::new_home().unwrap();
        let mut replay = Replay::new(&home).unwrap();
        // Harvest of a missing field, then a command with no known effects.
        let mut body = turn(1, &[vec![2, 499999, 1], vec![298, 1]]);
        let parsed = EndClientTurn::parse(&body).unwrap();
        assert_eq!(parsed.decoded.len(), 2);
        let notes = replay.apply(&mut home, &parsed, &body);
        assert_eq!(kinds(&notes), [(NoteKind::Rejected, Some(2)), (NoteKind::Unsupported, Some(298))], "{notes:?}");
        assert!(notes[0].to_string().starts_with(&format!(
            "command_index=0 type=2 ({}): ", parsed.decoded[0].meaning())), "{}", notes[0]);

        let notes = replay.apply(&mut home, &parsed, &body);
        assert_eq!(kinds(&notes), [(NoteKind::Duplicate, None)]);

        body.push(0);
        let notes = replay.apply(&mut home, &EndClientTurn::parse(&body).unwrap(), &body);
        assert_eq!(kinds(&notes).last(), Some(&(NoteKind::Undecodable, None)), "{notes:?}");
    }

    #[test]
    fn an_unsupported_error_keeps_its_kind_through_context() {
        use anyhow::Context;
        let command = super::super::tests::schema_command(298, vec![]);
        let error = Err::<(), _>(Unsupported("not here")).context("at the lake").unwrap_err();
        let note = ReplayNote::failed(3, &command, &error);
        assert_eq!(note.kind, NoteKind::Unsupported);
        assert!(note.contains("command_index=3 type=298") && note.contains("at the lake: not here"));
        assert_eq!(ReplayNote::failed(3, &command, &anyhow::anyhow!("no")).kind, NoteKind::Rejected);
    }
}
