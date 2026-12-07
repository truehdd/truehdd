//! Codes on warning and error records.
//!
//! A record keeps its code when its message is reworded, so these values are part of
//! the command-line contract, as the exit codes are. A check of the library carries its
//! rule id instead, the one `verify` prints.

use crate::exit::{self, ExitError};
use truehd::utils::diagnostic::{Rule, RuleId};

pub const TRAILING_BYTES: &str = "input.trailing_bytes";
pub const EXTRACT_ERROR: &str = "stream.extract_error";
pub const PARSE_ERROR: &str = "stream.parse_error";
pub const DECODE_ERROR: &str = "stream.decode_error";
pub const PROTECTION_MISMATCH: &str = "evolution.protection_mismatch";
pub const SILENCE_WRITTEN: &str = "concealment.silence_written";
pub const GAP_FILLED: &str = "concealment.gap_filled";
pub const METADATA_AFTER_PROBE: &str = "bed_conform.metadata_after_probe";
pub const BED_EXCEEDS_DECODED_CHANNELS: &str = "bed_conform.bed_exceeds_decoded_channels";
pub const BED_DIFFERS_FROM_MAJOR_SYNC: &str = "bed_conform.bed_differs_from_major_sync";
pub const DECLARED_OBJECTS_WITHOUT_METADATA: &str = "bed_conform.declared_objects_without_metadata";
pub const NO_OBJECT_AUDIO_METADATA: &str = "output.no_object_audio_metadata";
pub const FINALIZE_FAILED: &str = "output.finalize_failed";

/// A failure that has one of the codes above, as the context of its cause.
#[derive(Debug)]
pub struct Coded {
    pub code: &'static str,
    pub message: String,
}

impl std::fmt::Display for Coded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// The code of the error a command ended with, and the rule where a check of the
/// library is its cause. An error without a code of its own takes the one of its exit
/// code.
pub fn of(error: &anyhow::Error) -> (&'static str, Option<RuleId>) {
    let exit = error
        .chain()
        .find_map(|error| error.downcast_ref::<ExitError>());
    let source = exit.map_or(error, |exit| &exit.source);

    let code = match source.downcast_ref::<Coded>() {
        Some(coded) => coded.code,
        None => match exit.map_or(exit::FAILURE, |exit| exit.code) {
            exit::INPUT => "error.input",
            exit::PARSE => "error.parse",
            exit::DECODE => "error.decode",
            exit::WRITE => "error.write",
            exit::NONCONFORMANT => "error.nonconformant",
            _ => "error.failure",
        },
    };
    let rule = Some(source.rule_id()).filter(|rule| *rule != RuleId::Unclassified);

    (code, rule)
}
