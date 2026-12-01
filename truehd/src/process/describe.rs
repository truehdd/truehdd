use std::fmt::Display;

use anyhow::Result;

use crate::process::extract::Extractor;
use crate::process::parse::Parser;
use crate::process::{PresentationMap, PresentationType};
use crate::structs::access_unit::AccessUnit;
use crate::structs::channel::{ChannelGroup, ChannelLabel, FbaChannelMeaning};
use crate::structs::sync::{FormatInfo, MajorSyncInfo};

/// What a stream says about itself at a major sync.
#[derive(Debug, Clone, PartialEq)]
pub struct StreamDescription {
    pub format_sync: u32,
    /// In Hz.
    pub sampling_frequency: u32,
    pub samples_per_access_unit: usize,
    pub variable_rate: bool,
    /// In kbps.
    pub peak_data_rate: u32,
    pub substreams: usize,
    pub substream_info: u8,
    pub extended_substream_info: u8,
    /// Whether the stream declares a 16-channel presentation, the one that carries
    /// objects.
    pub has_object_presentation: bool,
    /// One entry for each presentation the syntax has a place for. FBA has at least
    /// three, whatever the stream fills in.
    pub presentations: Vec<PresentationDescription>,
}

/// One presentation of a stream.
///
/// A field is `None` where the stream does not state it: FBB carries none of the
/// formats and levels, and a presentation without a substream carries nothing.
#[derive(Debug, Clone, PartialEq)]
pub struct PresentationDescription {
    pub index: usize,
    /// Channels of the substream the presentation ends at, which for the 16-channel
    /// presentation counts bed channels and objects together. `None` when that
    /// substream opens without a restart header to state it.
    pub channels: Option<u8>,
    pub presentation_type: PresentationType,
    /// Stated by a presentation of two channels.
    pub channel_format: Option<ChannelFormat>,
    /// Stated by a presentation whose only surrounds are Ls and Rs.
    pub surround_ex: Option<SurroundEx>,
    /// The channels in order. For the 16-channel presentation these are the channels
    /// of its bed.
    pub channel_assignment: Vec<ChannelLabel>,
    /// Whether dynamic range control is on unless the listener turns it off.
    pub drc_default: Option<bool>,
    /// In dBFS.
    pub dialogue_level: Option<i8>,
    /// In dB.
    pub mix_level: Option<u8>,
    /// Stated by a 16-channel presentation with a bed.
    pub channel_distribution: Option<bool>,
}

/// How the two channels of a presentation are to be heard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelFormat {
    Known(ChannelGroup),
    Reserved,
}

impl Display for ChannelFormat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Known(group) => group.fmt(f),
            Self::Reserved => write!(f, "Reserved"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SurroundEx {
    NotIndicated,
    NotEncoded,
    Encoded,
    Reserved,
}

impl Display for SurroundEx {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}",
            match self {
                Self::NotIndicated => "Not indicated",
                Self::NotEncoded => "Not encoded",
                Self::Encoded => "Encoded",
                Self::Reserved => "Reserved",
            }
        )
    }
}

// Bit 0 is L/R and bit 3 is Ls/Rs in both the 6ch and 8ch decoder channel assignment.
const ASSIGNMENT_LR: u16 = 1;
const ASSIGNMENT_LS_RS: u16 = 1 << 3;
// The 8ch surrounds besides Ls/Rs: Lb/Rb (bit 6), Cb (bit 7) and Lsd/Rsd (bit 9).
const EIGHTCH_ASSIGNMENT_OTHER_SURROUNDS: u16 = 1 << 6 | 1 << 7 | 1 << 9;

impl StreamDescription {
    /// Describes the stream that starts in `data`: the first access unit that can be
    /// read and carries a major sync. `None` when `data` holds none.
    ///
    /// The first megabyte of a stream is more than enough. Nothing is decoded.
    pub fn from_bytes(data: &[u8]) -> Result<Option<Self>> {
        let mut extractor = Extractor::default();
        let mut parser = Parser::default();
        parser.set_check_fifo(false);

        extractor.push_bytes(data);
        for frame in extractor.by_ref() {
            let Ok(frame) = frame else { continue };
            let Ok(access_unit) = parser.parse(&frame) else {
                continue;
            };

            if let Some(description) = Self::from_access_unit(&access_unit)? {
                return Ok(Some(description));
            }
        }

        Ok(None)
    }

    /// Describes the stream as `access_unit` states it. `None` when the access unit
    /// carries no major sync.
    pub fn from_access_unit(access_unit: &AccessUnit) -> Result<Option<Self>> {
        let Some(major_sync) = &access_unit.major_sync_info else {
            return Ok(None);
        };

        let sampling_frequency = major_sync.format_info.sampling_frequency_1()?;
        let fba = major_sync.channel_meaning.fba();
        let presentations = Presentations {
            major_sync,
            access_unit,
            map: PresentationMap::for_format_sync(
                major_sync.format_sync,
                major_sync.substream_info,
                major_sync.extended_substream_info,
            ),
        };

        Ok(Some(Self {
            format_sync: major_sync.format_sync,
            sampling_frequency,
            samples_per_access_unit: major_sync.format_info.samples_per_au()?,
            variable_rate: major_sync.variable_rate,
            peak_data_rate: major_sync.peak_data_rate as u32 * sampling_frequency / 16000,
            substreams: major_sync.substreams,
            substream_info: major_sync.substream_info,
            extended_substream_info: major_sync.extended_substream_info,
            // Bit 7 of substream_info selects the object presentation in FBA; in FBB the
            // upper nibble carries nothing.
            has_object_presentation: fba.is_some() && major_sync.substream_info >> 7 != 0,
            presentations: match fba {
                Some(channel_meaning) => presentations.fba(channel_meaning)?,
                None => presentations.fbb(),
            },
        }))
    }
}

struct Presentations<'a> {
    major_sync: &'a MajorSyncInfo,
    access_unit: &'a AccessUnit,
    map: PresentationMap,
}

impl Presentations<'_> {
    fn blank(&self, index: usize) -> PresentationDescription {
        PresentationDescription {
            index,
            channels: None,
            presentation_type: self.map.presentation_type_by_index(index),
            channel_format: None,
            surround_ex: None,
            channel_assignment: Vec::new(),
            drc_default: None,
            dialogue_level: None,
            mix_level: None,
            channel_distribution: None,
        }
    }

    fn channels_of_substream(&self, substream: usize) -> Option<u8> {
        let restart_header = self
            .access_unit
            .substream_segment
            .get(substream)?
            .block
            .first()?
            .restart_header
            .as_ref()?;
        Some(restart_header.max_matrix_chan + 1)
    }

    fn fba(&self, channel_meaning: &FbaChannelMeaning) -> Result<Vec<PresentationDescription>> {
        (0..self.major_sync.substreams.max(3))
            .map(|index| {
                let mut presentation = self.blank(index);

                // The channels are those of the substream the presentation ends at,
                // which a copy shares with the presentation it copies. The rest is the
                // presentation's own, as its decoder reads it.
                let Some(substream) = self.map.top_substream(index) else {
                    return Ok(presentation);
                };
                presentation.channels = self.channels_of_substream(substream);

                let format_info = &self.major_sync.format_info;
                match index {
                    0 => {
                        presentation.channel_format =
                            Some(ChannelFormat::Known(ChannelGroup::from_modifier(
                                format_info.twoch_decoder_channel_modifier,
                            )?));
                        presentation.drc_default = Some(channel_meaning.twoch_control_enabled);
                        presentation.dialogue_level =
                            Some(-(channel_meaning.twoch_dialogue_norm as i8));
                        presentation.mix_level = Some(channel_meaning.twoch_mix_level + 70);
                    }
                    1 => {
                        sixch_modifier(&mut presentation, format_info);
                        presentation.channel_assignment = ChannelLabel::from_sixch_channel(
                            format_info.sixch_decoder_channel_assignment,
                        )?;
                        presentation.drc_default = Some(channel_meaning.sixch_control_enabled);
                        presentation.dialogue_level =
                            Some(-(channel_meaning.sixch_dialogue_norm as i8));
                        presentation.mix_level = Some(channel_meaning.sixch_mix_level + 70);
                    }
                    2 => {
                        eightch_modifier(&mut presentation, format_info);
                        presentation.channel_assignment = ChannelLabel::from_eightch_channel(
                            format_info.eightch_decoder_channel_assignment,
                            self.major_sync.flags,
                        )?;
                        presentation.drc_default = Some(channel_meaning.eightch_control_enabled);
                        presentation.dialogue_level =
                            Some(-(channel_meaning.eightch_dialogue_norm as i8));
                        presentation.mix_level = Some(channel_meaning.eightch_mix_level + 70);
                    }
                    _ => self.sixteench(&mut presentation, channel_meaning)?,
                }

                Ok(presentation)
            })
            .collect()
    }

    fn sixteench(
        &self,
        presentation: &mut PresentationDescription,
        channel_meaning: &FbaChannelMeaning,
    ) -> Result<()> {
        // The object presentation reports levels even when the block that carries them is
        // absent, in which case they are the neutral pair.
        presentation.dialogue_level = Some(0);
        presentation.mix_level = Some(70);

        let Some(extra) = &channel_meaning.extra_channel_meaning else {
            return Ok(());
        };

        presentation.dialogue_level = Some(-(extra.sixteench_dialogue_norm as i8));
        presentation.mix_level = Some(extra.sixteench_mix_level + 70);

        if extra.dyn_object_only && extra.lfe_present {
            presentation.channel_assignment = vec![ChannelLabel::LFE];
        } else if extra.sixteench_content_description & 1 != 0 {
            presentation.channel_distribution = Some(extra.chan_distribute);
            if !extra.lfe_only {
                presentation.channel_assignment =
                    ChannelLabel::from_sixteenth_channel(extra.sixteench_channel_assignment)?;
            }
        }

        Ok(())
    }

    /// FBB declares one presentation, or two when substream 1 is also to be decoded.
    ///
    /// None of the FBA per-presentation metadata (channel modifiers, dialogue norm, mix
    /// level, Surround EX) exists in this syntax, so a presentation is just its channel
    /// count and where it sits in the map.
    fn fbb(&self) -> Vec<PresentationDescription> {
        let declared = if self.major_sync.substream_info & 8 != 0 {
            2
        } else {
            1
        };

        (0..declared.min(self.major_sync.substreams))
            .map(|index| PresentationDescription {
                channels: self.channels_of_substream(index),
                // FBB carries no per-presentation channel assignment, so the order
                // comes from the stream's arrangement, the same way the decoder
                // takes it. Absent when the arrangement does not cover the
                // presentation, so nothing is claimed about it.
                channel_assignment: self
                    .access_unit
                    .get_channel_labels(index)
                    .unwrap_or_default(),
                ..self.blank(index)
            })
            .collect()
    }
}

fn sixch_modifier(presentation: &mut PresentationDescription, format_info: &FormatInfo) {
    let assignment = format_info.sixch_decoder_channel_assignment as u16;
    multichannel_modifier(
        presentation,
        format_info.sixch_decoder_channel_modifier,
        assignment == ASSIGNMENT_LR,
        assignment & ASSIGNMENT_LS_RS != 0,
    );
}

fn eightch_modifier(presentation: &mut PresentationDescription, format_info: &FormatInfo) {
    let assignment = format_info.eightch_decoder_channel_assignment;
    multichannel_modifier(
        presentation,
        format_info.eightch_decoder_channel_modifier,
        assignment == ASSIGNMENT_LR,
        assignment & ASSIGNMENT_LS_RS != 0 && assignment & EIGHTCH_ASSIGNMENT_OTHER_SURROUNDS == 0,
    );
}

/// A 6ch or 8ch decoder channel modifier is the channel format of a two-channel
/// presentation, the Surround EX flag of one whose surrounds are Ls/Rs, and otherwise
/// carries nothing.
fn multichannel_modifier(
    presentation: &mut PresentationDescription,
    modifier: u8,
    two_channel: bool,
    surround_ex: bool,
) {
    if two_channel {
        presentation.channel_format = Some(
            ChannelGroup::from_multichannel_modifier(modifier)
                .map_or(ChannelFormat::Reserved, ChannelFormat::Known),
        );
    } else if surround_ex {
        presentation.surround_ex = Some(match modifier {
            0 => SurroundEx::NotIndicated,
            1 => SurroundEx::NotEncoded,
            2 => SurroundEx::Encoded,
            _ => SurroundEx::Reserved,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::structs::block::Block;
    use crate::structs::restart_header::RestartHeader;
    use crate::structs::sync::MAJOR_SYNC_FBA;

    fn describe(major_sync: MajorSyncInfo, mut access_unit: AccessUnit) -> StreamDescription {
        access_unit.major_sync_info = Some(major_sync);
        StreamDescription::from_access_unit(&access_unit)
            .unwrap()
            .unwrap()
    }

    #[test]
    fn a_stream_is_described_from_its_first_bytes() {
        let stream =
            StreamDescription::from_bytes(include_bytes!("../../tests/assets/fba_atmos_obj.mlp"))
                .unwrap()
                .unwrap();

        let objects = &stream.presentations[3];
        assert!(stream.has_object_presentation);
        assert_eq!(objects.channels, Some(16));
        assert_eq!(objects.channel_assignment, [ChannelLabel::LFE]);
        assert_eq!(objects.dialogue_level, Some(-31));
    }

    #[test]
    fn a_substream_without_a_restart_header_has_no_channel_count() {
        let major_sync = MajorSyncInfo {
            format_sync: MAJOR_SYNC_FBA,
            substreams: 1,
            ..Default::default()
        };

        let stream = describe(major_sync, AccessUnit::default());

        assert_eq!(stream.presentations[0].channels, None);
    }

    /// With `substream_info` 0x1C the six-channel presentation takes both substreams
    /// and the eight-channel one is the two-channel presentation again.
    #[test]
    fn a_copy_has_the_channel_count_of_the_presentation_it_copies() {
        let major_sync = MajorSyncInfo {
            format_sync: MAJOR_SYNC_FBA,
            substreams: 2,
            substream_info: 0x1C,
            ..Default::default()
        };
        let mut access_unit = AccessUnit::default();
        for (substream, max_matrix_chan) in [(0, 1), (1, 5)] {
            access_unit.substream_segment[substream].block = vec![Block {
                restart_header: Some(RestartHeader {
                    max_matrix_chan,
                    ..Default::default()
                }),
                ..Default::default()
            }];
        }

        let stream = describe(major_sync, access_unit);

        assert_eq!(stream.presentations[2].channels, Some(2));
    }

    #[test]
    fn presentations_report_their_own_channel_modifier() {
        let format_info = FormatInfo {
            twoch_decoder_channel_modifier: 0,
            sixch_decoder_channel_modifier: 3,
            sixch_decoder_channel_assignment: 1,
            eightch_decoder_channel_modifier: 2,
            eightch_decoder_channel_assignment: 1,
            ..Default::default()
        };
        let stream = describe(
            MajorSyncInfo {
                format_sync: MAJOR_SYNC_FBA,
                ..Default::default()
            },
            AccessUnit::default(),
        );

        let mut sixch = stream.presentations[1].clone();
        sixch_modifier(&mut sixch, &format_info);
        let mut eightch = stream.presentations[2].clone();
        eightch_modifier(&mut eightch, &format_info);

        assert_eq!(sixch.channel_format, Some(ChannelFormat::Reserved));
        assert_eq!(
            eightch.channel_format,
            Some(ChannelFormat::Known(ChannelGroup::LbinRbin))
        );
    }
}
