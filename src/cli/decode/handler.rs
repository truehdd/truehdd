use super::output::AudioWriter;
use crate::caf::{CAFWriter, parse_caf_file};
use crate::cli::command::{AudioFormat, FrameRate, WarpMode};
use crate::code;
use crate::damf::{BedInstance, Configuration, Data, Event};
use crate::out::is_stdout;
use anyhow::{Result, bail};
use indicatif::ProgressBar;
use log::{info, warn};
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;
use truehd::structs::channel::ChannelLabel;

const EMPTY_BED_INDICES: &[usize] = &[];
const TARGET_BED_CHANNELS: usize = 10;

pub struct DecodeHandler {
    output_path: Option<PathBuf>,
    format: AudioFormat,
    bed_conform: bool,
    metadata_only: bool,
    warp_mode: Option<WarpMode>,
    frame_rate: Option<FrameRate>,
    audio_writer: Option<AudioWriter>,
    metadata_writer: Option<BufWriter<File>>,
    current_audio_path: Option<PathBuf>,
    produced_files: Vec<PathBuf>,
    segment_index: u32,
    segment_start_au: u64,
    sample_buffer: Vec<i32>,
    progress_buffer: String,
    has_atmos: bool,
    prev_events: Vec<Event>,
    bed_indices: Option<Vec<usize>>,
    /// The bed the stream's major sync names for its objects, when it declares any.
    declared_bed: Option<Vec<usize>>,
    /// Whether the open segment took its layout from `declared_bed`.
    laid_out_as_declared: bool,
    pub(crate) decoded_frames: u64,
    pub total_samples: u64,
    pub final_sample_rate: u32,
    segment_start_samples: u64,
    segment_start_frames: u64,
    segment_start_time: f64,
    segment_first_file: usize,
    segments: Vec<SegmentSummary>,
    is_segmented: bool,
    pub start_time: Instant,

    // Bed conformance buffering
    atmos_probe_buffer: Vec<Vec<i32>>, // Buffer samples before we know channel layout
    atmos_probe_range: u64,            // How many AUs to probe before giving up
    atmos_probing: bool,               // Whether we're still probing for Atmos
    buffered_channel_count: usize,     // Channel count of buffered samples
    buffered_sample_rate: u32,         // Sample rate of buffered samples
    buffered_channel_labels: Vec<ChannelLabel>, // Channel order of buffered samples

    // Cached channel count to avoid recalculation
    effective_channel_count: Option<usize>, // Final channel count for audio writer

    /// Channel order the decoder produced, as the audio writer should describe it.
    /// Empty once the written channels stop being the decoded ones, which is what
    /// bed conformance does.
    channel_labels: Vec<ChannelLabel>,

    // Cached bed conformance parameters to avoid recalculation during audio writes
    cached_bed_indices: Option<Vec<usize>>, // Resolved bed indices for performance
    cached_num_object_channels: usize,      // Number of object channels
    cached_bed_channel_map: Option<Vec<Option<usize>>>, // Pre-computed bed channel mapping

    // Flag to track if current frame was processed during probing finalization
    current_frame_processed: bool,
}

/// A stretch of a presentation written as one set of files.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SegmentSummary {
    /// The stream's access unit index the segment starts at.
    pub start_frame: u64,
    /// Seconds of the stream decoded before the segment.
    pub start_time: f64,
    pub frames: u64,
    pub samples: u64,
    pub sample_rate: u32,
    pub format: &'static str,
    /// Channels in the written audio, or decoded where none is written.
    pub channels: usize,
    /// Bed channels and objects among `channels`, for a segment with object audio
    /// metadata.
    pub atmos: Option<(usize, usize)>,
    pub files: Vec<PathBuf>,
}

// Structure to hold channel count information
#[derive(Debug, Clone)]
struct ChannelInfo {
    total_channels: usize,
    bed_channels: usize,
    object_channels: usize,
    is_bed_conformed: bool,
}

impl ChannelInfo {
    fn add_s(number: usize) -> String {
        if number > 1 { "s" } else { "" }.to_string()
    }
    fn description(&self) -> String {
        if self.is_bed_conformed || self.bed_channels > 0 || self.object_channels > 0 {
            format!(
                "{} bed channel{} + {} object{}",
                self.bed_channels,
                Self::add_s(self.bed_channels),
                self.object_channels,
                Self::add_s(self.object_channels)
            )
        } else {
            format!(
                "{} channel{}",
                self.total_channels,
                Self::add_s(self.total_channels)
            )
        }
    }

    /// Create ChannelInfo for bed-conformed audio
    fn for_atmos(original_count: usize, bed_indices: &[usize], bed_conform: bool) -> Self {
        let bed_channels = bed_indices.len();
        let object_channels = original_count.saturating_sub(bed_channels);
        // Only conformance rewrites the layout, replacing the bed with a full 7.1.2 one.
        // Otherwise the decoded channels are written through untouched.
        let total_channels = if bed_conform {
            TARGET_BED_CHANNELS + object_channels
        } else {
            original_count
        };

        Self {
            total_channels,
            bed_channels,
            object_channels,
            is_bed_conformed: bed_conform,
        }
    }

    /// Create ChannelInfo for regular audio (no Atmos breakdown)
    fn for_regular(channel_count: usize) -> Self {
        Self {
            total_channels: channel_count,
            bed_channels: 0,
            object_channels: 0,
            is_bed_conformed: false,
        }
    }
}

/// The channel order to describe in the output file.
///
/// The decoder's labels only describe the file while the written channels are the
/// decoded ones. Bed conformance rewrites the layout around a full 7.1.2 bed, so the
/// labels no longer say where anything ended up and none are reported.
fn describing_labels(
    decoded_labels: &[ChannelLabel],
    decoded_channels: usize,
    written_channels: usize,
) -> Vec<ChannelLabel> {
    if written_channels == decoded_channels {
        decoded_labels.to_vec()
    } else {
        Vec::new()
    }
}

impl DecodeHandler {
    fn extract_samples_into_buffer(
        &mut self,
        decoded: &truehd::process::decode::DecodedAccessUnit,
    ) {
        self.sample_buffer.clear();
        self.sample_buffer
            .reserve(decoded.sample_length * decoded.channel_count);
        for row in &decoded.pcm_data[..decoded.sample_length] {
            self.sample_buffer
                .extend_from_slice(&row[..decoded.channel_count]);
        }
    }

    fn extract_samples_from_frame(
        decoded: &truehd::process::decode::DecodedAccessUnit,
    ) -> Vec<i32> {
        let mut frame_samples = Vec::with_capacity(decoded.sample_length * decoded.channel_count);
        for row in &decoded.pcm_data[..decoded.sample_length] {
            frame_samples.extend_from_slice(&row[..decoded.channel_count]);
        }
        frame_samples
    }

    pub(crate) fn new(
        output_path: Option<PathBuf>,
        format: AudioFormat,
        bed_conform: bool,
        metadata_only: bool,
        warp_mode: Option<WarpMode>,
        frame_rate: Option<FrameRate>,
        atmos_probe_range: u64,
    ) -> Self {
        // Probing exists to name and conform the audio file, so it is only
        // needed when audio is written
        let atmos_probing = bed_conform && format == AudioFormat::Caf && !metadata_only;
        let atmos_probe_range = if atmos_probing { atmos_probe_range } else { 0 };

        Self {
            output_path,
            format,
            bed_conform,
            metadata_only,
            warp_mode,
            frame_rate,
            audio_writer: None,
            metadata_writer: None,
            current_audio_path: None,
            produced_files: Vec::new(),
            segment_index: 0,
            segment_start_au: 0,
            sample_buffer: Vec::with_capacity(160 * 16), // TrueHD theoretical maximum
            progress_buffer: String::with_capacity(64),
            has_atmos: false,
            prev_events: Vec::new(),
            bed_indices: None,
            declared_bed: None,
            laid_out_as_declared: false,
            decoded_frames: 0,
            total_samples: 0,
            final_sample_rate: 48000,
            segment_start_samples: 0,
            segment_start_frames: 0,
            segment_start_time: 0.0,
            segment_first_file: 0,
            segments: Vec::new(),
            is_segmented: false,
            start_time: Instant::now(),

            // Bed conformance buffering
            atmos_probe_buffer: Vec::new(),
            atmos_probe_range,
            atmos_probing,
            buffered_channel_count: 0,
            buffered_sample_rate: 48000,
            buffered_channel_labels: Vec::new(),

            // Cached channel count
            effective_channel_count: None,
            channel_labels: Vec::new(),

            // Cached bed conformance parameters
            cached_bed_indices: None,
            cached_num_object_channels: 0,
            cached_bed_channel_map: None,

            // Frame processing flag
            current_frame_processed: false,
        }
    }

    /// Takes one access unit, with `gap` samples of silence ahead of it for the time the
    /// stream's timeline is missing there, or none. The silence is part of the access unit
    /// as far as the layout, the probe and the files are concerned, so it can open a
    /// segment and is buffered with the access unit it precedes; it is counted in the
    /// samples, and so in the positions of the metadata after it, but not as a frame.
    pub(crate) fn handle_decoded_frame(
        &mut self,
        mut decoded: truehd::process::decode::DecodedAccessUnit,
        gap: usize,
        stream_time: f64,
        pb: &Option<ProgressBar>,
        start_time: Instant,
    ) -> Result<()> {
        if decoded.is_duplicate {
            return Ok(());
        }

        // The first access unit of a segment gives its layout, whatever is written.
        if self.buffered_channel_count == 0 {
            self.segment_start_time = stream_time;
            self.buffered_channel_count = decoded.channel_count;
            self.buffered_sample_rate = decoded.sampling_frequency;
            self.buffered_channel_labels = decoded.channel_labels.clone();

            // A stream that declares its objects names their bed with them, so the
            // segment is laid out from its first access unit and nothing is probed.
            if self.atmos_probing
                && let Some(bed) = self.declared_bed.clone()
            {
                self.bed_indices = Some(bed);
                self.build_bed_conformance_cache(decoded.channel_count);
                self.atmos_probing = false;
                self.laid_out_as_declared = true;
            }
        }

        // Reset frame processing flag for new frame
        self.current_frame_processed = false;
        self.final_sample_rate = decoded.sampling_frequency;

        let own_samples = decoded.sample_length;
        if gap > 0 {
            decoded
                .pcm_data
                .splice(..0, std::iter::repeat_n([0; 16], gap));
            decoded.sample_length += gap;
            self.total_samples += gap as u64;
        }

        // Handle Atmos metadata
        for oamd in &decoded.oamd {
            let was_atmos = self.has_atmos;
            self.has_atmos = true;

            if !was_atmos {
                // Always extract bed indices when Atmos is detected (needed for channel descriptions)
                self.bed_indices = BedInstance::with_oamd_payload(oamd)
                    .first()
                    .map(|bed| bed.to_index_vec());

                if self.bed_conform {
                    let bed = self.bed_indices.as_deref().unwrap_or(EMPTY_BED_INDICES);
                    match &self.cached_bed_indices {
                        Some(laid_out) if laid_out != bed => warn!(
                            code = code::BED_DIFFERS_FROM_MAJOR_SYNC;
                            "Object audio metadata names another bed than the major sync, which this segment's audio follows"
                        ),
                        Some(_) => {}
                        None if self.effective_channel_count.is_none() => {
                            self.build_bed_conformance_cache(decoded.channel_count);
                        }
                        None if !self.laid_out_as_declared => warn!(
                            code = code::METADATA_AFTER_PROBE;
                            "Object audio metadata arrived after the {} access unit(s) probed for it, so this segment keeps its decoded bed. Raise --probe-range to conform it",
                            self.atmos_probe_range
                        ),
                        None => {}
                    }
                }

                // If we were probing, finalize now that we found Atmos
                if self.atmos_probing {
                    // Add current frame to buffer before finalizing
                    let frame_samples = Self::extract_samples_from_frame(&decoded);
                    self.atmos_probe_buffer.push(frame_samples);
                    self.finalize_probing_phase()?;

                    // Mark this frame as processed during finalization
                    self.current_frame_processed = true;
                }

                if let Some(ref base_path) = self.output_path {
                    let effective_base = self.get_base_path_with_segment(base_path);

                    if self.conforms_bed() {
                        rewrite_damf_header_for_bed_conform(
                            &effective_base,
                            oamd,
                            self.warp_mode,
                            self.frame_rate,
                        )?;
                    } else {
                        create_damf_header_file(
                            &effective_base,
                            oamd,
                            self.warp_mode,
                            self.frame_rate,
                        )?;
                    }

                    self.record_file(&create_path_with_suffix(&effective_base, "atmos"));
                }

                // Handle first-time Atmos file rename
                if self.audio_writer.is_some() && !was_atmos {
                    self.handle_atmos_rename(&decoded)?;
                }
            }

            self.write_metadata(oamd, decoded.sampling_frequency)?;
        }

        if !self.metadata_only {
            self.ensure_audio_writer(&decoded)?;

            // Only write audio if it wasn't already processed during probing finalization
            if !self.current_frame_processed {
                self.write_audio(&decoded)?;
            }
        }

        self.decoded_frames += 1;
        self.total_samples += own_samples as u64;

        self.update_progress(pb, start_time)?;

        Ok(())
    }

    /// Whether `decoded` differs from the open segment in what its file states once:
    /// the sampling rate and the channel count.
    pub(crate) fn segment_cannot_hold(
        &self,
        decoded: &truehd::process::decode::DecodedAccessUnit,
    ) -> bool {
        self.buffered_channel_count != 0
            && (self.buffered_channel_count != decoded.channel_count
                || self.buffered_sample_rate != decoded.sampling_frequency)
    }

    pub(crate) fn writes_to_stdout(&self) -> bool {
        self.output_path.as_deref().is_some_and(is_stdout)
    }

    /// Fails where `decoded` is in another layout than the raw PCM ahead of it, which has
    /// no header to state a second one in. The order of the channels is part of it.
    pub(crate) fn check_raw_layout(
        &self,
        decoded: &truehd::process::decode::DecodedAccessUnit,
    ) -> Result<()> {
        if self.segment_cannot_hold(decoded)
            || (self.buffered_channel_count != 0
                && self.buffered_channel_labels != decoded.channel_labels)
        {
            bail!(
                "the stream changes from {:?} at {} Hz to {:?} at {} Hz, which raw PCM on stdout cannot state; decode it to files instead",
                self.buffered_channel_labels,
                self.buffered_sample_rate,
                decoded.channel_labels,
                decoded.sampling_frequency
            );
        }
        Ok(())
    }

    /// Starts a new segment, named after `stream_au`, the stream's access unit index.
    pub(crate) fn handle_stream_restart(&mut self, stream_au: u64) -> Result<()> {
        info!(
            "Stream restart detected at AU {stream_au}, creating new segment {}",
            self.segment_index + 1
        );

        self.finalize()?;
        self.segment_index += 1;
        self.segment_start_au = stream_au;
        self.is_segmented = true;

        // Reset for new segment
        self.audio_writer = None;
        self.metadata_writer = None;
        self.current_audio_path = None;
        self.prev_events.clear();

        // Reset Atmos state for new segment
        self.has_atmos = false;
        self.bed_indices = None;
        self.laid_out_as_declared = false;

        // Reset buffering state for new segment
        self.atmos_probe_buffer.clear();
        self.atmos_probing =
            self.bed_conform && self.format == AudioFormat::Caf && !self.metadata_only;
        self.buffered_channel_count = 0;
        self.buffered_sample_rate = 48000;
        self.buffered_channel_labels.clear();
        self.effective_channel_count = None; // Reset cached channel count
        self.channel_labels.clear();
        self.cached_bed_indices = None; // Reset cached bed conformance parameters
        self.cached_num_object_channels = 0;
        self.cached_bed_channel_map = None;
        self.current_frame_processed = false; // Reset frame processing flag

        Ok(())
    }

    fn write_audio(&mut self, decoded: &truehd::process::decode::DecodedAccessUnit) -> Result<()> {
        // Handle buffering during Atmos probing phase
        if self.atmos_probing {
            return self.handle_probing_phase_audio(decoded);
        }

        // At this point, probing is done (if it was happening)
        // Calculate and cache channel count if not already done
        self.calculate_and_cache_channel_count(decoded);
        let channel_count = self.effective_channel_count.unwrap();

        if self.conforms_bed() {
            self.apply_bed_conformance_direct(decoded);
        } else {
            self.extract_samples_into_buffer(decoded);
        }

        if let Some(ref mut writer) = self.audio_writer {
            writer.write_pcm_samples(&self.sample_buffer, channel_count)?;
        }
        Ok(())
    }

    fn handle_probing_phase_audio(
        &mut self,
        decoded: &truehd::process::decode::DecodedAccessUnit,
    ) -> Result<()> {
        if self.atmos_probe_buffer.is_empty() {
            info!(
                "Starting Atmos probe buffering: {} channels, {} Hz (range: {} AUs)",
                decoded.channel_count, decoded.sampling_frequency, self.atmos_probe_range
            );
        }

        // Buffer the samples
        let frame_samples = Self::extract_samples_from_frame(decoded);
        self.atmos_probe_buffer.push(frame_samples);

        // Check if we should stop probing
        if self.atmos_probe_buffer.len() as u64 >= self.atmos_probe_range {
            self.finalize_probing_phase()?;
        }

        Ok(())
    }

    fn finalize_probing_phase(&mut self) -> Result<()> {
        info!(
            "Finalizing Atmos probe phase: {} buffered, has_atmos={}",
            self.atmos_probe_buffer.len(),
            self.has_atmos
        );

        self.atmos_probing = false;

        // Get channel info and cache the count
        let channel_info = self.get_channel_info(self.buffered_channel_count);
        self.effective_channel_count = Some(channel_info.total_channels);
        self.channel_labels = describing_labels(
            &self.buffered_channel_labels,
            self.buffered_channel_count,
            channel_info.total_channels,
        );

        // Create audio writer with correct channel count
        if let Some(ref base_path) = self.output_path {
            let audio_path = self.get_audio_path(base_path);
            info!(
                "Creating audio file: {} ({})",
                audio_path.display(),
                channel_info.description()
            );

            self.audio_writer = Some(self.create_audio_writer_for_format(
                audio_path.clone(),
                self.buffered_sample_rate,
                channel_info.total_channels,
            )?);
            self.record_file(&audio_path);
            self.current_audio_path = Some(audio_path);
        }

        // Write all buffered samples
        self.write_buffered_samples(channel_info.total_channels)?;

        // Clear the buffer to free memory
        self.atmos_probe_buffer.clear();

        Ok(())
    }

    fn write_buffered_samples(&mut self, channel_count: usize) -> Result<()> {
        // Clone the buffer to avoid borrowing conflicts
        let buffered_frames = self.atmos_probe_buffer.clone();
        let apply_bed_conform = self.conforms_bed();
        let original_channel_count = self.buffered_channel_count;

        if let Some(ref mut writer) = self.audio_writer {
            for frame_samples in &buffered_frames {
                if apply_bed_conform {
                    // Apply bed conformance to buffered samples
                    let bed_indices = self.bed_indices.clone();
                    let conformed_samples = Self::apply_bed_conformance_to_samples_static(
                        frame_samples,
                        original_channel_count,
                        &bed_indices,
                    );
                    writer.write_pcm_samples(&conformed_samples, channel_count)?;
                } else {
                    writer.write_pcm_samples(frame_samples, channel_count)?;
                }
            }
        }
        Ok(())
    }

    fn apply_bed_conformance_to_samples_static(
        samples: &[i32],
        original_channel_count: usize,
        bed_indices: &Option<Vec<usize>>,
    ) -> Vec<i32> {
        let bed_indices = bed_indices.as_deref().unwrap_or(EMPTY_BED_INDICES);
        let target_bed_channels = TARGET_BED_CHANNELS;
        let num_object_channels = original_channel_count.saturating_sub(bed_indices.len());
        let sample_frames = samples.len() / original_channel_count;

        let mut conformed_samples =
            Vec::with_capacity(sample_frames * (target_bed_channels + num_object_channels));

        for sample_idx in 0..sample_frames {
            // Handle bed channels (0-9)
            for target_bed_ch in 0..target_bed_channels {
                if let Some(source_ch_pos) =
                    bed_indices.iter().position(|&idx| idx == target_bed_ch)
                {
                    conformed_samples
                        .push(samples[sample_idx * original_channel_count + source_ch_pos]);
                } else {
                    conformed_samples.push(0i32);
                }
            }

            // Handle object channels
            for obj_ch in 0..num_object_channels {
                let source_ch = bed_indices.len() + obj_ch;
                conformed_samples.push(samples[sample_idx * original_channel_count + source_ch]);
            }
        }

        conformed_samples
    }

    /// Whether this segment's audio is written around a full 7.1.2 bed. Settled once
    /// the segment's channel count is, since the audio file's header states it.
    fn conforms_bed(&self) -> bool {
        self.cached_bed_channel_map.is_some()
    }

    fn get_channel_info(&self, original_count: usize) -> ChannelInfo {
        if self.has_atmos || self.conforms_bed() {
            let bed_indices = self.bed_indices.as_deref().unwrap_or(EMPTY_BED_INDICES);
            ChannelInfo::for_atmos(original_count, bed_indices, self.conforms_bed())
        } else {
            ChannelInfo::for_regular(original_count)
        }
    }

    /// Get channel info that always shows Atmos breakdown when available (for display purposes)
    fn get_display_channel_info(&self, original_count: usize) -> ChannelInfo {
        if self.has_atmos && self.bed_indices.is_some() {
            let bed_indices = self.bed_indices.as_deref().unwrap_or(EMPTY_BED_INDICES);
            ChannelInfo::for_atmos(original_count, bed_indices, self.conforms_bed())
        } else {
            ChannelInfo::for_regular(original_count)
        }
    }

    fn build_bed_conformance_cache(&mut self, original_channel_count: usize) {
        if self.bed_conform && self.cached_bed_indices.is_none() {
            let bed_indices = self
                .bed_indices
                .as_deref()
                .unwrap_or(EMPTY_BED_INDICES)
                .to_vec();
            if bed_indices.len() > original_channel_count {
                warn!(
                    code = code::BED_EXCEEDS_DECODED_CHANNELS;
                    "Object audio metadata declares a bed of {} channel(s) but only {} are decoded, so this segment keeps its decoded channels",
                    bed_indices.len(),
                    original_channel_count
                );
                return;
            }
            self.cached_num_object_channels = original_channel_count - bed_indices.len();

            // Pre-compute bed channel mapping for faster lookup
            let mut channel_map = vec![None; TARGET_BED_CHANNELS];
            for (source_pos, &target_ch) in bed_indices.iter().enumerate() {
                if target_ch < TARGET_BED_CHANNELS {
                    channel_map[target_ch] = Some(source_pos);
                }
            }

            self.cached_bed_indices = Some(bed_indices);
            self.cached_bed_channel_map = Some(channel_map);
        }
    }

    fn apply_bed_conformance_direct(
        &mut self,
        decoded: &truehd::process::decode::DecodedAccessUnit,
    ) {
        let channel_map = self.cached_bed_channel_map.as_ref().unwrap();
        let bed_indices_len = self.cached_bed_indices.as_ref().unwrap().len();
        let total_output_channels = TARGET_BED_CHANNELS + self.cached_num_object_channels;

        self.sample_buffer.clear();
        self.sample_buffer
            .reserve(decoded.sample_length * total_output_channels);

        let objects = bed_indices_len..bed_indices_len + self.cached_num_object_channels;

        for row in &decoded.pcm_data[..decoded.sample_length] {
            // Handle bed channels using pre-computed mapping
            for &source_pos in channel_map.iter().take(TARGET_BED_CHANNELS) {
                if let Some(source_pos) = source_pos {
                    self.sample_buffer.push(row[source_pos]);
                } else {
                    self.sample_buffer.push(0i32);
                }
            }

            self.sample_buffer.extend_from_slice(&row[objects.clone()]);
        }
    }

    fn create_audio_writer_for_format(
        &self,
        path: PathBuf,
        sample_rate: u32,
        channel_count: usize,
    ) -> Result<AudioWriter> {
        match self.format {
            AudioFormat::Caf => AudioWriter::create_caf(
                path,
                sample_rate,
                channel_count as u32,
                &self.channel_labels,
            ),
            AudioFormat::Pcm => AudioWriter::create_pcm(path),
            AudioFormat::W64 => AudioWriter::create_w64(
                path,
                sample_rate,
                channel_count as u32,
                &self.channel_labels,
            ),
        }
    }

    fn calculate_and_cache_channel_count(
        &mut self,
        decoded: &truehd::process::decode::DecodedAccessUnit,
    ) {
        if self.effective_channel_count.is_none() {
            let channel_info = self.get_channel_info(decoded.channel_count);
            self.effective_channel_count = Some(channel_info.total_channels);
            self.channel_labels = describing_labels(
                &decoded.channel_labels,
                decoded.channel_count,
                channel_info.total_channels,
            );
        }
    }

    fn write_metadata(
        &mut self,
        oamd: &truehd::structs::oamd::ObjectAudioMetadataPayload,
        sample_rate: u32,
    ) -> Result<()> {
        if self.output_path.is_none() {
            return Ok(());
        }

        if self.metadata_writer.is_none()
            && let Some(ref base_path) = self.output_path
        {
            let metadata_path = self.get_metadata_path(base_path);
            if !metadata_path.as_os_str().is_empty() {
                info!("Creating metadata file: {}", metadata_path.display());
                self.metadata_writer = Some(BufWriter::new(File::create(&metadata_path)?));
                self.record_file(&metadata_path);
            }
        }

        if let Some(ref mut writer) = self.metadata_writer {
            let segment_relative_pos = if self.is_segmented {
                self.total_samples
                    .saturating_sub(self.segment_start_samples)
            } else {
                self.total_samples
            };

            let mut conf =
                Configuration::with_oamd_payload(oamd, sample_rate, segment_relative_pos)?;

            // A payload describing no object has nothing to add, and must not pass for
            // the state the next one is compared with.
            if conf.events.is_empty() {
                return Ok(());
            }

            let (mut events_diff, remove_header) = if !self.prev_events.is_empty() {
                (
                    Event::compare_event_vectors(&self.prev_events, &conf.events),
                    true,
                )
            } else {
                (conf.events.clone(), false)
            };

            if conf.restates_current_state && remove_header {
                Event::drop_re_asserted_ramps(&mut events_diff);
            }

            self.prev_events = conf.events.clone();
            conf.events = events_diff;
            let oamd_str = conf.serialize_events(remove_header);

            write!(writer, "{oamd_str}")?;
            writer.flush()?;
        }
        Ok(())
    }

    fn ensure_audio_writer(
        &mut self,
        decoded: &truehd::process::decode::DecodedAccessUnit,
    ) -> Result<()> {
        // Don't create audio writer if we're still in probing phase
        if self.atmos_probing {
            return Ok(());
        }

        if self.audio_writer.is_none() {
            // Make sure we have calculated the channel count
            self.calculate_and_cache_channel_count(decoded);
            let channel_count = self.effective_channel_count.unwrap();

            if self.writes_to_stdout() {
                info!(
                    "Writing raw PCM to stdout: 24-bit little-endian, {} Hz, {:?}",
                    decoded.sampling_frequency, self.channel_labels
                );
                self.audio_writer = Some(AudioWriter::pcm_to_stdout());
            } else if let Some(ref base_path) = self.output_path {
                let audio_path = if self.has_atmos {
                    self.get_atmos_audio_path(base_path)
                } else {
                    self.get_audio_path(base_path)
                };

                let channel_info = self.get_channel_info(decoded.channel_count);
                info!(
                    "Creating audio file: {} ({})",
                    audio_path.display(),
                    channel_info.description()
                );

                self.audio_writer = Some(self.create_audio_writer_for_format(
                    audio_path.clone(),
                    decoded.sampling_frequency,
                    channel_count,
                )?);
                self.record_file(&audio_path);
                self.current_audio_path = Some(audio_path);
            }
        }
        Ok(())
    }

    fn handle_atmos_rename(
        &mut self,
        decoded: &truehd::process::decode::DecodedAccessUnit,
    ) -> Result<()> {
        if let (Some(base_path), Some(current_path)) = (&self.output_path, &self.current_audio_path)
        {
            let new_path = self.get_atmos_audio_path(base_path);
            if current_path != &new_path {
                // Use centralized display logic that shows Atmos breakdown when available
                let channel_info = self.get_display_channel_info(decoded.channel_count);

                info!(
                    "Renaming audio file to: {} ({})",
                    new_path.display(),
                    channel_info.description()
                );

                if let Some(mut writer) = self.audio_writer.take() {
                    writer.finish()?;
                    drop(writer);
                    std::fs::rename(current_path, &new_path)?;

                    // Channel count is already calculated and cached

                    // Reopen the renamed file
                    let file = std::fs::OpenOptions::new()
                        .read(true)
                        .write(true)
                        .open(&new_path)?;

                    self.audio_writer = Some(match self.format {
                        AudioFormat::Caf => {
                            use std::io::{BufWriter, Seek};
                            let mut temp_file = file.try_clone()?;
                            let file_info = parse_caf_file(&mut temp_file)?;
                            temp_file.seek(std::io::SeekFrom::End(0))?;
                            AudioWriter::Caf(CAFWriter::from_parsed_info(
                                BufWriter::new(file),
                                file_info,
                            )?)
                        }
                        _ => unreachable!("Presentation 3 should always use CAF format"),
                    });
                    let renamed_from = current_path.clone();
                    self.produced_files.retain(|path| path != &renamed_from);
                    self.record_file(&new_path);
                    self.current_audio_path = Some(new_path);
                }
            }
        }
        Ok(())
    }

    fn update_progress(&mut self, pb: &Option<ProgressBar>, start_time: Instant) -> Result<()> {
        if let Some(pb) = pb
            && self.decoded_frames.is_multiple_of(30)
        {
            let elapsed = start_time.elapsed();
            let audio_duration = self.total_samples as f64 / self.final_sample_rate as f64;
            let speed = audio_duration / elapsed.as_secs_f64();

            // Use reusable buffer for progress message to avoid allocations
            self.progress_buffer.clear();
            use crate::timestamp::time_str;
            use std::fmt::Write;
            write!(
                &mut self.progress_buffer,
                "speed: {:.1}x | timestamp: {}",
                speed,
                time_str(audio_duration)
            )
            .expect("Writing to String should not fail");
            pb.set_message(self.progress_buffer.clone());
        }
        Ok(())
    }

    fn get_base_path_with_segment(&self, base_path: &Path) -> PathBuf {
        if self.segment_index > 0 {
            let filename = base_path.file_name().unwrap().to_string_lossy();
            let parent = base_path.parent().unwrap_or(Path::new("."));
            parent.join(format!("{}_{}", filename, self.segment_start_au))
        } else {
            base_path.to_path_buf()
        }
    }

    fn get_audio_path(&self, base_path: &Path) -> PathBuf {
        let base = self.get_base_path_with_segment(base_path);
        if self.has_atmos {
            self.get_atmos_audio_path_from_base(&base)
        } else {
            let ext = match self.format {
                AudioFormat::Caf => "caf",
                AudioFormat::Pcm => "pcm",
                AudioFormat::W64 => "wav",
            };
            add_extension(&base, ext)
        }
    }

    fn get_atmos_audio_path(&self, base_path: &Path) -> PathBuf {
        let base = self.get_base_path_with_segment(base_path);
        self.get_atmos_audio_path_from_base(&base)
    }

    fn get_atmos_audio_path_from_base(&self, base: &Path) -> PathBuf {
        add_extension(base, "atmos.audio")
    }

    fn get_metadata_path(&self, base_path: &Path) -> PathBuf {
        let base = self.get_base_path_with_segment(base_path);
        if self.has_atmos {
            add_extension(&base, "atmos.metadata")
        } else {
            PathBuf::new() // Empty path for non-Atmos
        }
    }

    fn record_file(&mut self, path: &Path) {
        if !self.produced_files.iter().any(|known| known == path) {
            self.produced_files.push(path.to_path_buf());
        }
    }

    /// Takes the bed the major sync names, for the segments that start from here on.
    pub(crate) fn set_declared_bed(&mut self, bed: Option<Vec<usize>>) {
        self.declared_bed = bed;
    }

    /// Files written for this presentation, in creation order.
    pub(crate) fn produced_files(&self) -> &[PathBuf] {
        &self.produced_files
    }

    /// Channels in the written audio, once known.
    pub(crate) fn channel_count(&self) -> Option<usize> {
        self.effective_channel_count
    }

    /// What the open segment is written as.
    pub(crate) fn format_name(&self) -> &'static str {
        match (self.has_atmos, self.format) {
            (true, _) => "damf",
            (false, AudioFormat::Caf) => "caf",
            (false, AudioFormat::Pcm) => "pcm",
            (false, AudioFormat::W64) => "w64",
        }
    }

    pub(crate) fn finalize(&mut self) -> Result<()> {
        if self.metadata_only && !self.has_atmos && self.decoded_frames > 0 {
            warn!(
                code = code::NO_OBJECT_AUDIO_METADATA;
                "No object audio metadata in this presentation, nothing written"
            );
        }
        if self.conforms_bed() && !self.has_atmos {
            warn!(
                code = code::DECLARED_OBJECTS_WITHOUT_METADATA;
                "The major sync declares objects but no object audio metadata arrived, so this segment's audio is laid out around a 7.1.2 bed without a master to describe it"
            );
        }

        if self.atmos_probing && !self.atmos_probe_buffer.is_empty() {
            self.finalize_probing_phase()?;
        }

        if let Some(ref mut writer) = self.audio_writer {
            writer.finish()?;
        }
        if let Some(ref mut writer) = self.metadata_writer {
            writer.flush()?;
        }
        self.close_segment();
        Ok(())
    }

    fn close_segment(&mut self) {
        let samples = self.total_samples - self.segment_start_samples;
        let files = self.produced_files[self.segment_first_file..].to_vec();
        if samples == 0 && files.is_empty() {
            return;
        }

        let channels = self
            .effective_channel_count
            .unwrap_or(self.buffered_channel_count);
        let atmos = self.has_atmos.then(|| {
            let bed = self.bed_indices.as_ref().map_or(0, Vec::len);
            let objects = self.buffered_channel_count.saturating_sub(bed);
            (channels.saturating_sub(objects), objects)
        });

        self.segments.push(SegmentSummary {
            start_frame: self.segment_start_au,
            start_time: self.segment_start_time,
            frames: self.decoded_frames - self.segment_start_frames,
            samples,
            sample_rate: self.buffered_sample_rate,
            format: self.format_name(),
            channels,
            atmos,
            files,
        });

        self.segment_start_samples = self.total_samples;
        self.segment_start_frames = self.decoded_frames;
        self.segment_first_file = self.produced_files.len();
    }

    /// The segments closed so far, in stream order.
    pub(crate) fn segments(&self) -> &[SegmentSummary] {
        &self.segments
    }
}

/// The master states the frame rate its timecode is in. The stream does not carry one, so
/// it is written from the caller's choice and defaults to what it has always been.
fn apply_frame_rate(damf_data: &mut Data, frame_rate: Option<FrameRate>) {
    if let Some(frame_rate) = frame_rate
        && let Some(presentation) = damf_data.presentations_mut().first_mut()
    {
        presentation.fps = Some(frame_rate.into());
    }
}

fn apply_warp_mode_override(damf_data: &mut Data, warp_mode: Option<WarpMode>) {
    if let Some(cli_warp_mode) = warp_mode
        && let Some(presentation) = damf_data.presentations_mut().first_mut()
        && presentation.warp_mode.is_none()
    {
        presentation.warp_mode = Some(cli_warp_mode.into());
    }
}

pub fn create_damf_header_file(
    base_path: &Path,
    oamd: &truehd::structs::oamd::ObjectAudioMetadataPayload,
    warp_mode: Option<WarpMode>,
    frame_rate: Option<FrameRate>,
) -> Result<()> {
    let header_path = create_path_with_suffix(base_path, "atmos");
    let mut damf_data = Data::with_oamd_payload(oamd, base_path);
    apply_warp_mode_override(&mut damf_data, warp_mode);
    apply_frame_rate(&mut damf_data, frame_rate);
    write_damf_header_to_file(&header_path, &damf_data)
}

pub fn rewrite_damf_header_for_bed_conform(
    base_path: &Path,
    oamd: &truehd::structs::oamd::ObjectAudioMetadataPayload,
    warp_mode: Option<WarpMode>,
    frame_rate: Option<FrameRate>,
) -> Result<()> {
    let header_path = create_path_with_suffix(base_path, "atmos");
    let mut damf_data = Data::with_oamd_payload_bed_conform(oamd, base_path);
    apply_warp_mode_override(&mut damf_data, warp_mode);
    apply_frame_rate(&mut damf_data, frame_rate);
    write_damf_header_to_file(&header_path, &damf_data)
}

fn write_damf_header_to_file(header_path: &Path, damf_data: &Data) -> Result<()> {
    info!("Creating DAMF header file: {}", header_path.display());
    let mut header_writer = BufWriter::new(File::create(header_path)?);
    let header_str = &damf_data.serialize_damf();
    write!(header_writer, "{header_str}")?;
    header_writer.flush()?;
    Ok(())
}

/// Append `ext` to the file name. `Path::with_extension` would replace whatever
/// follows the last dot instead, so an output base such as `Movie.2024.1080p`
/// would lose its last component and no longer match the DAMF header, which
/// names its audio and metadata files by appending.
fn add_extension(base_path: &Path, ext: &str) -> PathBuf {
    if base_path
        .extension()
        .is_some_and(|existing| existing == ext)
    {
        base_path.to_path_buf()
    } else {
        create_path_with_suffix(base_path, ext)
    }
}

fn create_path_with_suffix(base_path: &Path, suffix: &str) -> PathBuf {
    let mut path = base_path.to_path_buf();
    let new_name = format!(
        "{}.{}",
        base_path.file_name().unwrap().to_string_lossy(),
        suffix
    );
    path.set_file_name(new_name);
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Without bed conformance every decoded channel is written through as-is,
    /// so the reported channel count has to match the PCM layout exactly.
    /// Getting this wrong produces a CAF/W64 header that disagrees with its own
    /// payload, which downstream Atmos tooling rejects.
    #[test]
    fn atmos_without_bed_conform_keeps_bed_channels() {
        // 12 decoded channels: an LFE-only bed plus 11 objects.
        let info = ChannelInfo::for_atmos(12, &[3], false);

        assert_eq!(info.total_channels, 12);
        assert_eq!(info.bed_channels, 1);
        assert_eq!(info.object_channels, 11);
        assert!(!info.is_bed_conformed);
    }

    #[test]
    fn atmos_with_bed_conform_expands_to_full_bed() {
        let info = ChannelInfo::for_atmos(12, &[3], true);

        assert_eq!(info.total_channels, TARGET_BED_CHANNELS + 11);
        assert_eq!(info.bed_channels, 1);
        assert_eq!(info.object_channels, 11);
        assert!(info.is_bed_conformed);
    }

    #[test]
    fn atmos_without_bed_indices_reports_all_channels_as_objects() {
        let info = ChannelInfo::for_atmos(12, EMPTY_BED_INDICES, false);

        assert_eq!(info.total_channels, 12);
        assert_eq!(info.object_channels, 12);
    }

    #[test]
    fn a_bed_larger_than_the_decoded_channels_is_not_conformed() {
        let mut handler =
            DecodeHandler::new(None, AudioFormat::Caf, true, false, None, None, 12000);
        handler.has_atmos = true;
        handler.bed_indices = Some((0..10).collect());

        handler.build_bed_conformance_cache(8);

        assert!(!handler.conforms_bed());
    }

    /// The metadata of the first access units is withheld, as in a stream where it
    /// first arrives after the probe range.
    #[test]
    fn a_declared_bed_is_laid_out_before_any_metadata_arrives() {
        use truehd::process::stream::StreamDecoder;

        let mut handler = DecodeHandler::new(None, AudioFormat::Caf, true, false, None, None, 1);
        handler.set_declared_bed(Some(vec![3]));

        let frames = StreamDecoder::for_presentation(3)
            .unwrap()
            .push_bytes(include_bytes!(
                "../../../truehd/tests/assets/fba_atmos_obj.mlp"
            ))
            .unwrap();
        for (index, frame) in frames.iter().enumerate() {
            for presentation in frame.presentations.iter() {
                let mut decoded = presentation.decoded.clone();
                if index < 4 {
                    decoded.oamd.clear();
                }
                handler
                    .handle_decoded_frame(decoded, 0, 0.0, &None, Instant::now())
                    .unwrap();
            }
        }

        assert_eq!(handler.channel_count(), Some(TARGET_BED_CHANNELS + 15));
    }

    #[test]
    fn a_payload_without_objects_does_not_restart_the_metadata_file() {
        use truehd::structs::oamd::{EXAMPLE_DATA, ObjectAudioMetadataPayload};

        let dir = tempfile::tempdir().unwrap();
        let mut handler = DecodeHandler::new(
            Some(dir.path().join("out")),
            AudioFormat::Caf,
            false,
            false,
            None,
            None,
            12000,
        );
        handler.has_atmos = true;
        let objects = ObjectAudioMetadataPayload::read(EXAMPLE_DATA).unwrap();
        let mut none = ObjectAudioMetadataPayload::read(EXAMPLE_DATA).unwrap();
        none.object_element = None;

        for oamd in [&objects, &none, &objects] {
            handler.write_metadata(oamd, 48000).unwrap();
        }

        let metadata = std::fs::read_to_string(dir.path().join("out.atmos.metadata")).unwrap();
        assert_eq!(metadata.matches("sampleRate").count(), 1);
    }

    /// The DAMF header names its audio and metadata files by appending to the
    /// base name, so the paths written have to agree with it exactly.
    #[test]
    fn atmos_file_set_shares_one_base_name() {
        for base in ["out", "out.thd", "Movie.2024.1080p", "trailing."] {
            let base = Path::new(base);
            let header = create_path_with_suffix(base, "atmos");
            let audio = add_extension(base, "atmos.audio");
            let metadata = add_extension(base, "atmos.metadata");

            let stem = header.to_string_lossy();
            let stem = stem.strip_suffix(".atmos").unwrap();
            assert_eq!(audio, Path::new(&format!("{stem}.atmos.audio")));
            assert_eq!(metadata, Path::new(&format!("{stem}.atmos.metadata")));
        }
    }

    #[test]
    fn added_extension_is_not_repeated() {
        assert_eq!(
            add_extension(Path::new("out.caf"), "caf"),
            Path::new("out.caf")
        );
    }

    #[test]
    fn atmos_channel_count_never_exceeds_the_decoded_count() {
        // A bed assignment claiming more channels than the presentation decodes must
        // not inflate the header past the payload.
        let bed: Vec<usize> = (0..10).collect();
        let info = ChannelInfo::for_atmos(2, &bed, false);

        assert_eq!(info.total_channels, 2);
    }
}
