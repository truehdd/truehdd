use crate::log_or_err;
use crate::process::{MAX_PRESENTATIONS, PresentationMap, PresentationType};
use crate::structs::access_unit::AccessUnit;
use crate::structs::block::Block;
use crate::structs::channel::ChannelLabel;
use crate::structs::oamd::ObjectAudioMetadataPayload;
use crate::utils::dither::fill_dither_31eb;
use crate::utils::errors::DecodeError;
use anyhow::{Result, anyhow, bail};
use log::info;
use std::collections::VecDeque;

/// Call `$function::<N>` with `N` the number of terms the matrix has, so that the
/// products of a sample are straight multiply-adds rather than a loop.
macro_rules! by_term_count {
    ($terms:expr, $function:ident $args:tt) => {
        by_term_count!(@arms $terms, $function, $args, 0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15)
    };
    (@arms $terms:expr, $function:ident, $args:tt, $($n:literal)*) => {
        match $terms.count {
            $($n => $function::<$n> $args,)*
            _ => $function::<16> $args,
        }
    };
}

/// Decodes access units to PCM audio samples.
///
/// Converts parsed [`AccessUnit`] structures into 24-bit PCM audio data.
#[derive(Default)]
pub struct Decoder {
    state: DecoderState,
}

impl Decoder {
    /// Decodes an access unit to PCM audio samples.
    ///
    /// Returns a [`DecodedAccessUnit`] containing 24-bit PCM samples organized
    /// as `[sample_index][channel_index]` with up to 160 samples and 16 channels.
    ///
    /// This method now internally uses the multi-presentation decode path.
    pub fn decode_presentation(
        &mut self,
        access_unit: &AccessUnit,
        presentation: usize,
    ) -> Result<DecodedAccessUnit> {
        // Create presentation array with only the requested presentation
        let mut required_presentations = [false; MAX_PRESENTATIONS];
        required_presentations[presentation] = true;

        // Not through `decode_presentations`: only the one result is built, rather
        // than an array of four boxed and the result cloned out of it.
        self.state
            .decode_access_unit(access_unit, &required_presentations)?;

        // Read the flag and reset it, ahead of the result that reports it: built
        // last, the result is built where it is returned.
        let substream_info_changed = std::mem::take(&mut self.state.substream_info_changed);

        match self.state.effective_presentations.iter().position(|&p| p) {
            Some(i) => Ok(self.state.create_decoded_result(i, substream_info_changed)),
            None => Err(anyhow!("Failed to get presentation {presentation}")),
        }
    }

    /// Decodes an access unit to PCM audio samples, into a result that is
    /// already there.
    ///
    /// As [`decode_presentation`](Self::decode_presentation), which builds a new
    /// [`DecodedAccessUnit`] for every access unit, with an allocation for its
    /// samples and one for each of its other vectors. Here the samples of the
    /// access unit are written over those `decoded` holds and its vectors are
    /// reused, so one `DecodedAccessUnit`, which [`Default`] gives, serves a
    /// whole stream.
    ///
    /// Every field of `decoded` is written, and `pcm_data` is left with the
    /// rows of the access unit, as `decode_presentation` returns them, whatever
    /// its length was.
    pub fn decode_presentation_into(
        &mut self,
        access_unit: &AccessUnit,
        presentation: usize,
        decoded: &mut DecodedAccessUnit,
    ) -> Result<()> {
        let mut required_presentations = [false; MAX_PRESENTATIONS];
        required_presentations[presentation] = true;

        self.state
            .decode_access_unit(access_unit, &required_presentations)?;

        let substream_info_changed = std::mem::take(&mut self.state.substream_info_changed);

        match self.state.effective_presentations.iter().position(|&p| p) {
            Some(i) => {
                self.state
                    .fill_decoded_result(i, substream_info_changed, decoded);
                Ok(())
            }
            None => Err(anyhow!("Failed to get presentation {presentation}")),
        }
    }

    /// Decodes multiple presentations from an access unit.
    ///
    /// Takes a boolean array indicating which presentations are required
    /// and returns an array of optional decoded access units.
    pub fn decode_presentations(
        &mut self,
        access_unit: &AccessUnit,
        required_presentations: &[bool; MAX_PRESENTATIONS],
    ) -> Result<Box<[Option<DecodedAccessUnit>; MAX_PRESENTATIONS]>> {
        // Use the optimized shared decode method
        let result = self
            .state
            .decode_access_unit_presentations(access_unit, required_presentations)?;

        // Reset the flag after reading it
        self.state.substream_info_changed = false;

        Ok(Box::new(result))
    }

    /// Sets the failure level for validation errors.
    ///
    /// - `log::Level::Error`: Only fail on Error level messages (default)
    /// - `log::Level::Warn`: Fail on Warning level and above (strict mode)
    pub fn set_fail_level(&mut self, level: log::Level) {
        self.state.fail_level = level;
    }

    /// Resets stream state after a fatal decode failure.
    ///
    /// After a decode error, internal DSP state (filter memory, matrix
    /// coefficients, dither state) may be partially updated; continuing would
    /// produce corrupt audio. Calling this drops all stream state while
    /// preserving the fail level, so decoding can resume at the next access
    /// unit carrying a major sync.
    ///
    /// Must be called in lockstep with
    /// [`Parser::reset_for_next_major_sync`](crate::process::parse::Parser::reset_for_next_major_sync)
    /// at the same point in the frame sequence.
    pub fn reset_for_next_major_sync(&mut self) {
        self.state = DecoderState {
            fail_level: self.state.fail_level,
            ..Default::default()
        };
    }
}

/// The result of decoding an access unit to PCM audio.
///
/// Contains 24-bit signed integer samples in sample-major ordering
/// (`pcm_data[sample_index][channel_index]`) with associated metadata.
#[derive(Debug, Clone)]
pub struct DecodedAccessUnit {
    /// Sampling frequency in Hz.
    ///
    /// This is the sampling frequency used for the audio data.
    pub sampling_frequency: u32,

    /// Number of valid samples in this access unit.
    ///
    /// This indicates how many samples in the `pcm_data` array contain
    /// valid audio data. The remaining samples should be ignored.
    pub sample_length: usize,

    /// Channel count for the audio data.
    ///
    /// This is determined by the stream configuration and indicates how many
    /// channels are present in the audio data.
    pub channel_count: usize,

    /// PCM audio samples organized as `[sample_index][channel_index]`.
    ///
    /// Contains 24-bit signed integer samples with sample-major ordering.
    /// - Dimensions: one row of 16 channels per sample of the access unit, so at least
    ///   `sample_length` rows
    /// - Valid data length: Determined by `sample_length`
    /// - Channel count: Determined by stream configuration
    pub pcm_data: Vec<[i32; 16]>,

    /// Channel labels for the audio data.
    ///
    /// Contains labels for each channel in the audio data, providing
    /// descriptive names for each channel.
    pub channel_labels: Vec<ChannelLabel>,

    /// Optional object audio metadata payload.
    ///
    /// Contains spatial audio metadata when present in the stream.
    pub oamd: Vec<ObjectAudioMetadataPayload>,

    /// Indicates whether this access unit covers the time of the previous one.
    ///
    /// This is `true` when its restart header states the output timing of the
    /// access unit before it, as the first access unit after a seamless branch
    /// does when the stream before the branch runs one access unit past it. The
    /// samples are a second rendering of time already decoded, alike but seldom
    /// bit for bit. Downstream applications should discard this frame.
    pub is_duplicate: bool,

    /// Samples the stream's timeline is missing ahead of this access unit.
    ///
    /// Non-zero when its restart header states an output time a short way past
    /// the end of the previous access unit: at most 75 ms, beyond which the jump
    /// reads as another timeline rather than missing time, or 128 access units
    /// where [`AccessUnit::follows_lost_data`] shows that frames were lost, the
    /// longest a stream goes without a major sync to resume at. It is what a remux
    /// leaves where it dropped an access unit at a seamless branch that was not
    /// an overlap, and what damage leaves where it cost the stream a few access
    /// units. A player that writes this many samples of silence ahead of
    /// the access unit stays on the stream's timeline; one that does not runs
    /// that much early from here on.
    ///
    /// The time is known modulo 65,536 samples, so a join of two unrelated streams
    /// can land in that window by chance and read the same. The positions of a
    /// [`StreamDecoder`](crate::process::stream::StreamDecoder) do not count it.
    pub gap_before: usize,

    /// Indicates whether this access unit triggered a substream info change.
    ///
    /// This is `true` when the substream count, substream_info or
    /// extended_substream_info changed, indicating that channel layout may have
    /// changed requiring new output files.
    pub substream_info_changed: bool,
}

impl Default for DecodedAccessUnit {
    /// No samples of no channels, as a result to decode into.
    fn default() -> Self {
        Self {
            sampling_frequency: 0,
            sample_length: 0,
            channel_count: 0,
            pcm_data: vec![],
            channel_labels: vec![],
            oamd: vec![],
            is_duplicate: false,
            gap_before: 0,
            substream_info_changed: false,
        }
    }
}

#[derive(Debug, Clone)]
#[repr(C)]
pub struct DecoderSubstreamState {
    pub restart_sync_word: u16,
    pub output_timing: u16,
    pub max_bits: u8,
    /// Every output of the access unit folded into one word, sign removed, so the widest
    /// of them can be compared with `max_bits` once per substream.
    pub output_bits: u32,
    pub min_chan: usize,
    pub max_chan: usize,
    pub max_matrix_chan: usize,
    pub dither_shift: u32,
    pub dither_seed: u32,
    pub lossless_check_i32_accum: i32,
    pub ch_assign: [usize; 16],

    pub block_size: usize,

    pub primitive_matrices: usize,
    pub matrix_ch: [u8; 16],
    pub frac_bits: [u8; 16],
    pub cf_shift_code: [i8; 16],
    pub dither_scale: [u8; 16],
    pub delta_precision: [u8; 16],
    pub delta_cf: [[i32; 16]; 16],
    pub m_coeff: [[i32; 16]; 16],

    pub output_shift: [i8; 16],
    pub quantiser_step_size: [u32; 16],

    pub order: [[usize; 16]; 2],
    pub coeff_q: [[i32; 16]; 2],
    pub coeff: [[[i32; 8]; 16]; 2],
    pub coeff_state: [[[i32; 8]; 16]; 2],

    pub dither_table: [i32; 256],
    pub decoded_sample_len: usize,

    pub rematrix_buffer: Box<[[i32; 16]; 160]>,
    pub output_buffer: Box<[[i32; 16]; 160]>,
    pub zero_samples: usize,
    pub channel_labels: Vec<ChannelLabel>,
}

impl Default for DecoderSubstreamState {
    fn default() -> Self {
        Self {
            restart_sync_word: 0,
            output_timing: 0,
            max_bits: 0,
            output_bits: 0,
            min_chan: 0,
            max_chan: 0,
            max_matrix_chan: 0,
            dither_shift: 0,
            dither_seed: 0,
            lossless_check_i32_accum: 0,
            ch_assign: [0; 16],

            block_size: 8,

            primitive_matrices: 0,
            matrix_ch: [0; 16],
            frac_bits: [0; 16],
            cf_shift_code: [0; 16],
            dither_scale: [0; 16],
            delta_precision: [0; 16],
            delta_cf: [[0; 16]; 16],
            m_coeff: [[0; 16]; 16],

            output_shift: [0; 16],
            quantiser_step_size: [0; 16],

            order: [[0; 16]; 2],
            coeff_q: [[0; 16]; 2],
            coeff: [[[0; 8]; 16]; 2],
            coeff_state: [[[0; 8]; 16]; 2],

            dither_table: [0; 256],
            decoded_sample_len: 0,

            rematrix_buffer: Box::new([[0; 16]; 160]),
            output_buffer: Box::new([[0; 16]; 160]),
            zero_samples: 0,
            channel_labels: vec![],
        }
    }
}

/// Decode-time checks stay fail-fast; they report on samples rather than on bitstream
/// syntax, and a decode that continues past one produces wrong audio.
impl crate::utils::diagnostic::DiagnosticSink for DecoderState {
    fn fail_level(&self) -> log::Level {
        self.fail_level
    }
}

#[derive(Debug)]
#[repr(C)]
pub struct DecoderState {
    pub fail_level: log::Level,

    pub valid: bool,
    pub counter: usize,
    pub has_valid_branch: bool,
    pub has_invalid_branch: bool,
    pub follows_lost_data: bool,
    pub has_duplicate_timing: bool,
    /// Samples between the end of the previous access unit and the output time the
    /// restart header of this one states, when that is a short step forward. See
    /// [`DecodedAccessUnit::gap_before`].
    pub gap_before: usize,

    pub sampling_frequency: u32,
    pub samples_per_au: usize,

    pub presentation_map: Option<PresentationMap>,
    pub presentation: usize,
    pub effective_presentations: [bool; MAX_PRESENTATIONS],

    pub channel_labels: Vec<ChannelLabel>,

    pub substreams: usize,
    pub substream_mask: u8,
    pub substream_info: u8,
    pub extended_substream_info: u8,

    pub substream_index: usize,
    pub substream_state: [DecoderSubstreamState; MAX_PRESENTATIONS],

    pub rematrix_buffer: [[i32; 16]; 160],
    pub output_buffer: [[i32; 16]; 160],
    pub zero_samples: usize,
    pub oamd: VecDeque<ObjectAudioMetadataPayload>,
    pub substream_info_changed: bool,
}

impl Default for DecoderState {
    fn default() -> Self {
        Self {
            fail_level: log::Level::Error,
            valid: false,
            counter: 0,
            has_valid_branch: false,
            has_invalid_branch: false,
            follows_lost_data: false,
            has_duplicate_timing: false,
            gap_before: 0,
            sampling_frequency: 0,
            samples_per_au: 0,
            presentation_map: None,
            presentation: 0,
            effective_presentations: core::array::from_fn(|_| false),
            channel_labels: vec![],
            substreams: 0,
            substream_mask: 0,
            substream_info: 0,
            extended_substream_info: 0,
            substream_index: 0,
            substream_state: core::array::from_fn(|_| DecoderSubstreamState::default()),
            rematrix_buffer: [[0; 16]; 160],
            output_buffer: [[0; 16]; 160],
            zero_samples: 0,
            oamd: VecDeque::with_capacity(4),
            substream_info_changed: false,
        }
    }
}

impl DecoderState {
    pub fn substream_state_mut(&mut self) -> Result<&mut DecoderSubstreamState> {
        Ok(&mut self.substream_state[self.substream_index])
    }

    pub fn substream_state(&self) -> Result<&DecoderSubstreamState> {
        Ok(&self.substream_state[self.substream_index])
    }

    pub fn decode_access_unit_presentations(
        &mut self,
        access_unit: &AccessUnit,
        required_presentations: &[bool; MAX_PRESENTATIONS],
    ) -> Result<[Option<DecodedAccessUnit>; MAX_PRESENTATIONS]> {
        self.decode_access_unit(access_unit, required_presentations)?;

        let mut result: [Option<DecodedAccessUnit>; MAX_PRESENTATIONS] =
            core::array::from_fn(|_| None);

        for (i, decoded) in result.iter_mut().enumerate() {
            if self.effective_presentations[i] {
                *decoded = Some(self.create_decoded_result(i, self.substream_info_changed));
            }
        }

        Ok(result)
    }

    /// Decode an access unit into the substreams' output buffers, without building
    /// any result from them.
    fn decode_access_unit(
        &mut self,
        access_unit: &AccessUnit,
        required_presentations: &[bool; MAX_PRESENTATIONS],
    ) -> Result<()> {
        access_unit.update_decoder_state(self)?;

        if !self.valid {
            self.update_presentations(required_presentations)?;
        }

        // Every major sync states the channel assignments, and may change them while
        // the presentations stay as they are.
        if access_unit.major_sync_info.is_some() {
            for (i, &required) in self.effective_presentations.iter().enumerate() {
                if required {
                    let presentation = self
                        .presentation_map
                        .and_then(|map| map.presentation_topped_by(i))
                        .unwrap_or(i);
                    self.substream_state[i].channel_labels = access_unit
                        .get_channel_labels(presentation)
                        .unwrap_or_default();
                }
            }
        }

        self.has_duplicate_timing = false;
        self.gap_before = 0;
        self.oamd.clear();

        // Only the object presentation is described by this metadata, and its audio does
        // not depend on it, so a payload that cannot be read costs that payload alone.
        if self.effective_presentations[3]
            && let Some(extra_data) = &access_unit.extra_data
            && let Some(evo_frame) = &extra_data.evo_frame
        {
            for evo_payload in &evo_frame.evo_payloads {
                if evo_payload.evo_payload_id != 11 {
                    continue;
                }

                match ObjectAudioMetadataPayload::read(&evo_payload.evo_payload_byte) {
                    Ok(mut oamd) => {
                        oamd.evo_sample_offset =
                            evo_payload.evo_payload_config.smploffst.unwrap_or_default() as u64;
                        self.oamd.push_back(oamd);
                    }
                    Err(error) => log_or_err!(
                        self,
                        log::Level::Warn,
                        anyhow!(DecodeError::UnreadableObjectAudioMetadata(
                            error.to_string()
                        ))
                    ),
                }
            }
        }

        for i in 0..=self.presentation {
            if (self.substream_mask >> i) & 1 == 0 {
                continue;
            }

            let substream_segment = &access_unit.substream_segment[i];

            self.substream_index = i;
            let ss_state = &mut self.substream_state[self.substream_index];
            ss_state.decoded_sample_len = 0;

            for block in substream_segment.block.iter() {
                block.update_decoder_state(self)?;
                self.decode_multi(block)?;
            }

            // After the blocks, since a restart header among them starts the state over.
            self.substream_state[i].zero_samples = substream_segment
                .terminator
                .as_ref()
                .filter(|terminator| terminator.zero_samples_indicated)
                .map_or(0, |terminator| terminator.zero_samples as usize);
        }

        self.valid = true;
        self.counter += 1;

        Ok(())
    }

    fn update_presentations(
        &mut self,
        required_presentations: &[bool; MAX_PRESENTATIONS],
    ) -> Result<()> {
        let Some(presentation_map) = self.presentation_map else {
            bail!("Presentation map not initialized");
        };

        self.substream_mask =
            presentation_map.substream_mask_by_required_presentations(required_presentations);

        self.effective_presentations =
            presentation_map.effective_presentations(required_presentations)?;

        if let Some(highest_required) = required_presentations.iter().rposition(|&r| r) {
            match presentation_map.presentation_type_by_index(highest_required) {
                PresentationType::Invalid => {
                    if let Some(highest) = presentation_map
                        .max_independent_presentation()
                        .and_then(|slot| presentation_map.presentation_topped_by(slot))
                    {
                        info!(
                            "Presentation {highest_required} is not available, using presentation {highest}"
                        );
                    }
                }
                PresentationType::CopyOf(copy_index) => {
                    info!("Presentation {highest_required} is a copy of presentation {copy_index}")
                }
                _ => {}
            }
        }

        // Substreams are decoded up to this one, so it is the highest presentation
        // decoded, which need not be the one the highest request resolves to.
        self.presentation = self
            .effective_presentations
            .iter()
            .rposition(|&decoded| decoded)
            .unwrap_or(0);

        Ok(())
    }

    pub fn reset_decoder_substream_state(&mut self) {
        let ss_state = &mut self.substream_state[self.substream_index];
        *ss_state = DecoderSubstreamState {
            // The labels are only assigned when decoding starts or the layout
            // changes; a restart header must not erase them.
            channel_labels: std::mem::take(&mut ss_state.channel_labels),
            ..Default::default()
        }
    }

    fn decode_multi(&mut self, block: &Block) -> Result<()> {
        let DecoderSubstreamState {
            restart_sync_word,
            min_chan,
            max_chan,
            max_matrix_chan,
            dither_shift,
            // TODO: max_lsbs
            ch_assign,

            block_size,

            primitive_matrices,
            matrix_ch,
            dither_scale,

            output_shift,
            quantiser_step_size,

            order,
            coeff_q,
            ..
        } = *self.substream_state()?;

        let samples_per_au = self.samples_per_au;
        let current_substream_index = self.substream_index;

        // A block holds the rows its own header announced. One read under another
        // block size than the decoder is at reads as zeros past its last row.
        let mut padded_data = None;
        let block_data = match block.block_data.get(..block_size) {
            Some(rows) => rows,
            None => &padded_data.insert(padded_rows(&block.block_data))[..block_size],
        };
        let mut padded_lsb = None;
        let bypassed_lsb = match block.bypassed_lsb.get(..block_size) {
            Some(rows) => rows,
            None => &padded_lsb.insert(padded_rows(&block.bypassed_lsb))[..block_size],
        };

        // recorrelation
        {
            let ss_state = &mut self.substream_state[current_substream_index];
            let decoded_sample_len = ss_state.decoded_sample_len;
            let coeff = &ss_state.coeff;
            let coeff_state = &mut ss_state.coeff_state;
            let rows = &mut ss_state.rematrix_buffer[decoded_sample_len..][..block_size];
            let wide = restart_sync_word == 0x31EC;

            let filter = |chi: usize| {
                // Zero past each filter's order (an order of zero leaves stale
                // coefficients behind), so both can run at their full fixed length.
                let mut fir = [0i32; 8];
                for (tap, fir) in fir.iter_mut().enumerate() {
                    if tap < order[0][chi] {
                        *fir = coeff[0][chi][tap];
                    }
                }
                let mut iir = [0i32; 4];
                for (tap, iir) in iir.iter_mut().enumerate() {
                    if tap < order[1][chi] {
                        *iir = coeff[1][chi][tap];
                    }
                }

                Recorrelator {
                    fir,
                    iir,
                    orders: (order[0][chi], order[1][chi]),
                    shift: coeff_q[0][chi],
                    mask: !((1 << quantiser_step_size[chi]) - 1),
                }
            };

            for chi in min_chan..=max_chan {
                let [fir, iir] = &mut coeff_state.each_mut().map(|state| &mut state[chi]);
                recorrelate(&filter(chi), [fir, iir], block_data, rows, chi, wide)?;
            }
        }

        // lossless matrix
        if self.effective_presentations[current_substream_index] {
            let decoded_sample_len =
                self.substream_state[current_substream_index].decoded_sample_len;
            let block_rows = decoded_sample_len..decoded_sample_len + block_size;

            if let Some(presentation_map) = self.presentation_map {
                let substream_mask = presentation_map
                    .presentation_topped_by(current_substream_index)
                    .map_or(0, |presentation| {
                        presentation_map.substream_mask_by_index(presentation)
                    });

                for i in 0..=current_substream_index {
                    if (substream_mask >> i) & 1 == 0 {
                        continue;
                    }

                    let from = &self.substream_state[i];
                    let from_rows = &from.rematrix_buffer[block_rows.clone()];
                    let to_rows = &mut self.rematrix_buffer[block_rows.clone()];

                    // A channel at a time: a substream brings a few channels of the
                    // row, and a copy of that run is a call for a handful of bytes.
                    for chi in from.min_chan..=from.max_chan {
                        for (to, from) in to_rows.iter_mut().zip(from_rows) {
                            to[chi] = from[chi];
                        }
                    }
                }
            }

            let ss_state = &mut self.substream_state[current_substream_index];
            let rows = &mut self.rematrix_buffer[block_rows.clone()];
            let matrix_terms = if restart_sync_word == 0x31EA {
                max_matrix_chan + 3
            } else {
                max_matrix_chan + 1
            };

            // A matrix that bypasses bits writes below the step of its channel, so
            // its sum is kept whole.
            let matrix_mask = |pmi: usize, dest: usize| match block.bypassing >> pmi & 1 {
                0 => !((1 << quantiser_step_size[dest]) - 1),
                _ => !0,
            };

            // A matrix at a time over the whole block, not a sample at a time through
            // every matrix: the samples are independent of each other, so one matrix's
            // products overlap from one sample to the next, where the matrices of one
            // sample each wait on the channel the one before wrote. It also settles
            // once per block which products a matrix has at all.
            match restart_sync_word {
                0x31EA => {
                    let dither_seed = &mut ss_state.dither_seed;

                    for row in rows.iter_mut() {
                        let noise = noise_31ea(dither_seed, dither_shift);

                        row[max_matrix_chan + 1] = noise[0];
                        row[max_matrix_chan + 2] = noise[1];
                    }

                    #[allow(clippy::needless_range_loop)]
                    for pmi in 0..primitive_matrices {
                        let dest = matrix_ch[pmi] as usize;
                        let mask = matrix_mask(pmi, dest);
                        let terms = MatrixTerms::new(&ss_state.m_coeff[pmi][..matrix_terms], &[]);

                        apply_steady_matrix(&terms, rows, bypassed_lsb, pmi, dest, mask, None);
                    }
                }
                0x31EB => {
                    let dither_index_mask = samples_per_au.next_power_of_two() - 1;

                    if decoded_sample_len == 0 {
                        fill_dither_31eb(
                            &mut ss_state.dither_table[..=dither_index_mask],
                            &mut ss_state.dither_seed,
                        );
                    }

                    let dither_table = &ss_state.dither_table;

                    for pmi in 0..primitive_matrices {
                        let dest = matrix_ch[pmi] as usize;
                        let mask = matrix_mask(pmi, dest);
                        let terms = MatrixTerms::new(&ss_state.m_coeff[pmi][..matrix_terms], &[]);
                        let dither = Dither::new(
                            dither_table,
                            dither_index_mask,
                            primitive_matrices - pmi,
                            decoded_sample_len,
                            dither_scale[pmi],
                        );

                        apply_steady_matrix(&terms, rows, bypassed_lsb, pmi, dest, mask, dither);
                    }
                }
                0x31EC => {
                    let dither_index_mask = samples_per_au.next_power_of_two() - 1;

                    if decoded_sample_len == 0 {
                        fill_dither_31eb(
                            &mut ss_state.dither_table[..=dither_index_mask],
                            &mut ss_state.dither_seed,
                        );
                    }

                    let dither_table = &ss_state.dither_table;
                    let samples_per_au_recip = (1 << 16) / samples_per_au as i64;

                    for pmi in 0..primitive_matrices {
                        let dest = matrix_ch[pmi] as usize;
                        let mask = matrix_mask(pmi, dest);
                        let terms = MatrixTerms::new(
                            &ss_state.m_coeff[pmi][..matrix_terms],
                            &ss_state.delta_cf[pmi][..matrix_terms],
                        );
                        let dither = Dither::new(
                            dither_table,
                            dither_index_mask,
                            primitive_matrices - pmi,
                            decoded_sample_len,
                            dither_scale[pmi],
                        );

                        // Most matrices hold still over the access unit: without a
                        // delta there is nothing to interpolate, and no second
                        // product to take of every sample.
                        if !terms.has_delta() {
                            apply_steady_matrix(
                                &terms,
                                rows,
                                bypassed_lsb,
                                pmi,
                                dest,
                                mask,
                                dither,
                            );
                            continue;
                        }

                        by_term_count!(
                            terms,
                            apply_matrix(
                                &terms,
                                rows,
                                bypassed_lsb,
                                pmi,
                                dest,
                                mask,
                                |blki, acc_delta| {
                                    let blki_abs = (blki + decoded_sample_len) as i64;

                                    dither.map_or(0, |dither| dither.at(blki))
                                        + (acc_delta >> 18) * blki_abs * (samples_per_au_recip << 2)
                                }
                            )
                        );
                    }

                    if decoded_sample_len + block_size == samples_per_au {
                        for pmi in 0..primitive_matrices {
                            let m_coeff = &mut ss_state.m_coeff[pmi];
                            let delta_cf = &ss_state.delta_cf[pmi];
                            for chi in 0..=max_matrix_chan {
                                m_coeff[chi] += delta_cf[chi];
                            }
                        }
                    }
                }
                _ => {}
            }

            // remap
            {
                let output_rows = &mut ss_state.output_buffer[block_rows];

                if decoded_sample_len == 0 {
                    ss_state.output_bits = 0;
                }

                let mut lossless_check_data = 0;
                let mut output_bits = 0u32;

                // A channel at a time, so that its shift and its place are settled
                // once. The rows need no clearing: the channels written are the same
                // from one restart header to the next, which starts from zeroed rows.
                for chi in 0..max_matrix_chan + 1 {
                    let ch_assign = ch_assign[chi];
                    let output_shift = output_shift[chi];

                    for (row, output_row) in rows.iter().zip(output_rows.iter_mut()) {
                        let mut output = row[chi];

                        if output_shift < 0 {
                            output >>= -output_shift;
                        } else {
                            output <<= output_shift;
                        }

                        output_row[ch_assign] = output;

                        lossless_check_data ^= (output & 0xFFFFFF) << (chi & 7);
                        output_bits |= (output ^ (output >> 31)) as u32;
                    }
                }

                ss_state.output_bits |= output_bits;
                ss_state.lossless_check_i32_accum ^= lossless_check_data;
            }
        }

        // The restart header states how many bits the substream's outputs use, sign apart,
        // and the widest of them is only known once the access unit is complete. It is a
        // property of the decoded samples, so it cannot be checked while parsing, and a
        // per-block check would report the same violation up to four times over.
        let ss_state = self.substream_state()?;

        if self.effective_presentations[current_substream_index]
            && ss_state.decoded_sample_len + block_size == samples_per_au
            && ss_state.output_bits >> ss_state.max_bits != 0
        {
            let max_bits = ss_state.max_bits;

            log_or_err!(
                self,
                log::Level::Warn,
                anyhow!(DecodeError::OutputsExceedMaxBits {
                    substream: current_substream_index,
                    max_bits,
                })
            );
        }

        self.substream_state_mut()?.decoded_sample_len += block_size;

        Ok(())
    }

    /// The result of the access unit for the substream `presentation_idx`, in a
    /// new [`DecodedAccessUnit`].
    fn create_decoded_result(
        &self,
        presentation_idx: usize,
        substream_info_changed: bool,
    ) -> DecodedAccessUnit {
        let mut decoded = DecodedAccessUnit::default();

        self.fill_decoded_result(presentation_idx, substream_info_changed, &mut decoded);

        decoded
    }

    /// [`create_decoded_result`](Self::create_decoded_result) over a result that
    /// is already there: every field is written, and `pcm_data` is left with
    /// exactly the rows of the access unit whatever length it had, its
    /// allocation reused.
    fn fill_decoded_result(
        &self,
        presentation_idx: usize,
        substream_info_changed: bool,
        decoded: &mut DecodedAccessUnit,
    ) {
        let ss_state = &self.substream_state[presentation_idx];

        decoded.channel_labels.clone_from(&ss_state.channel_labels);
        decoded.sampling_frequency = self.sampling_frequency;
        decoded.sample_length = self.samples_per_au.saturating_sub(ss_state.zero_samples);
        decoded.channel_count = ss_state.max_matrix_chan + 1;
        decoded.pcm_data.clear();
        decoded
            .pcm_data
            .extend_from_slice(&ss_state.output_buffer[..self.samples_per_au.min(160)]);
        decoded.oamd.clear();
        if presentation_idx == 3 && self.effective_presentations[3] {
            decoded.oamd.extend(self.oamd.iter().cloned());
        }
        decoded.is_duplicate = self.has_duplicate_timing;
        decoded.gap_before = self.gap_before;
        decoded.substream_info_changed = substream_info_changed;
    }
}

/// The rows of a block followed by zeros, up to the longest block there is.
#[cold]
fn padded_rows<T: Copy + Default>(rows: &[[T; 16]]) -> Box<[[T; 16]; 160]> {
    let mut padded = Box::new([[T::default(); 16]; 160]);
    let len = rows.len().min(160);

    padded[..len].copy_from_slice(&rows[..len]);
    padded
}

/// The next sample of the two noise channels a 0x31EA substream's matrices read, each a
/// signed byte of the seed scaled by `dither_shift`.
fn noise_31ea(dither_seed: &mut u32, dither_shift: u32) -> [i32; 2] {
    let seed_shr7 = *dither_seed >> 7;
    let noise = [
        ((*dither_seed >> 15) as i8 as i32) << dither_shift,
        (seed_shr7 as i8 as i32) << dither_shift,
    ];

    *dither_seed = (seed_shr7 ^ (seed_shr7 << 5) ^ (*dither_seed << 16)) & 0x7FFFFF;

    noise
}

/// One channel's prediction filters, as a block runs them.
#[derive(Clone, Copy, Default)]
struct Recorrelator {
    fir: [i32; 8],
    iir: [i32; 4],
    /// How many coefficients each filter has. Those past them are zero.
    orders: (usize, usize),
    shift: i32,
    mask: i64,
}

/// The longest block, which is how far back a filter's states are kept while one
/// is decoded: newest first, the block's own below the eight it started with.
const STATE_BASE: usize = 160;

/// Run one channel's filters over a block, from the residuals in `block_data` to
/// the samples in `rows`. `history` holds the last eight states of each filter,
/// newest first, and is brought up to date.
fn recorrelate(
    filter: &Recorrelator,
    history: [&mut [i32; 8]; 2],
    block_data: &[[i32; 16]],
    rows: &mut [[i32; 16]],
    chi: usize,
    wide: bool,
) -> Result<()> {
    // The products of a sample are made one after the other, and most channels
    // have fewer than the twelve of two full filters: the second filter is
    // seldom there at all. An order past a filter's length runs it whole, zeros
    // and all.
    macro_rules! at_orders {
        ($fir:literal) => {
            match filter.orders.1 {
                0 => recorrelate_at::<$fir, 0>(filter, history, block_data, rows, chi, wide),
                1 => recorrelate_at::<$fir, 1>(filter, history, block_data, rows, chi, wide),
                2 => recorrelate_at::<$fir, 2>(filter, history, block_data, rows, chi, wide),
                3 => recorrelate_at::<$fir, 3>(filter, history, block_data, rows, chi, wide),
                _ => recorrelate_at::<$fir, 4>(filter, history, block_data, rows, chi, wide),
            }
        };
    }

    match filter.orders.0 {
        0 => at_orders!(0),
        1 => at_orders!(1),
        2 => at_orders!(2),
        3 => at_orders!(3),
        4 => at_orders!(4),
        5 => at_orders!(5),
        6 => at_orders!(6),
        7 => at_orders!(7),
        _ => at_orders!(8),
    }
}

/// [`recorrelate`] with the first `FIR` and `IIR` coefficients of the filters,
/// which is all of those that are not zero.
fn recorrelate_at<const FIR: usize, const IIR: usize>(
    filter: &Recorrelator,
    history: [&mut [i32; 8]; 2],
    block_data: &[[i32; 16]],
    rows: &mut [[i32; 16]],
    chi: usize,
    wide: bool,
) -> Result<()> {
    let fir: &[i32; FIR] = filter.fir[..FIR].try_into().unwrap();
    let iir: &[i32; IIR] = filter.iir[..IIR].try_into().unwrap();
    let (max_val, min_val) = if wide {
        (1i64 << 31, -(1i64 << 31))
    } else {
        (1i64 << 23, -(1i64 << 23))
    };
    let block_size = block_data.len().min(STATE_BASE);
    let mut fir_states = [0; STATE_BASE + 8];
    let mut iir_states = [0; STATE_BASE + 8];

    fir_states[STATE_BASE..].copy_from_slice(history[0]);
    iir_states[STATE_BASE..].copy_from_slice(history[1]);

    for blki in 0..block_size {
        let audio_data = block_data[blki][chi] as i64;
        let state_base = STATE_BASE - blki;

        let acc =
            dot_fixed(fir, &fir_states[state_base..]) + dot_fixed(iir, &iir_states[state_base..]);

        let pred = acc >> filter.shift;
        let fir_state = audio_data + (pred & filter.mask);
        let iir_state = fir_state - pred;

        if fir_state >= max_val {
            bail!(DecodeError::RecorrelatorPositiveSaturation(fir_state));
        } else if fir_state < min_val {
            bail!(DecodeError::RecorrelatorNegativeSaturation(fir_state));
        }

        if !(min_val..max_val).contains(&iir_state) {
            if wide {
                bail!(DecodeError::FilterBInputTooWide32(iir_state));
            } else {
                bail!(DecodeError::FilterBInputTooWide24(iir_state));
            }
        }

        fir_states[state_base - 1] = fir_state as i32;
        iir_states[state_base - 1] = iir_state as i32;

        rows[blki][chi] = fir_state as i32;
    }

    history[0].copy_from_slice(&fir_states[STATE_BASE - block_size..][..8]);
    history[1].copy_from_slice(&iir_states[STATE_BASE - block_size..][..8]);

    Ok(())
}

/// Sum of the products of `a` with the first `N` values of `b`, in 64 bits. A
/// length known at compile time unrolls into straight multiply-adds, where a
/// run-time one pays a loop, or a vector loop's set-up, for a handful of terms.
#[inline(always)]
fn dot_fixed<const N: usize>(a: &[i32; N], b: &[i32]) -> i64 {
    let b: &[i32; N] = b[..N].try_into().unwrap();
    let mut acc = 0i64;
    for i in 0..N {
        acc += a[i] as i64 * b[i] as i64;
    }
    acc
}

/// The products of one primitive matrix that are not zero: which channels of the
/// sample row it reads, and with which coefficients. A matrix of a 7.1 substream
/// often reads half of the eight channels, and one that only rescales a channel
/// reads one.
struct MatrixTerms {
    count: usize,
    channel: [u8; 16],
    coeff: [i32; 16],
    /// The coefficient deltas of the same channels, for the substream that
    /// interpolates its matrices.
    delta: [i32; 16],
}

impl MatrixTerms {
    /// From a matrix's coefficients and, where it has them, its deltas; a channel
    /// is kept when either is not zero.
    fn new(coeff: &[i32], delta: &[i32]) -> Self {
        let mut terms = Self {
            count: 0,
            channel: [0; 16],
            coeff: [0; 16],
            delta: [0; 16],
        };

        for (chi, &coeff) in coeff.iter().enumerate() {
            let delta = delta.get(chi).copied().unwrap_or(0);

            if coeff != 0 || delta != 0 {
                terms.channel[terms.count] = chi as u8;
                terms.coeff[terms.count] = coeff;
                terms.delta[terms.count] = delta;
                terms.count += 1;
            }
        }

        terms
    }

    /// Whether the matrix changes over the access unit.
    fn has_delta(&self) -> bool {
        self.delta[..self.count].iter().any(|&delta| delta != 0)
    }
}

/// The dither a matrix adds to its products, out of the table the substream
/// fills for each access unit.
#[derive(Clone, Copy)]
struct Dither<'a> {
    table: &'a [i32],
    index_mask: usize,
    /// The matrix takes its dither `2 * step + 1` entries apart, from entry
    /// `step` on: the later the matrix, the shorter its step.
    step: usize,
    /// The samples of the access unit decoded before the block.
    decoded: usize,
    shift: u32,
}

impl<'a> Dither<'a> {
    /// `None` for a matrix that has no scale for it, and adds none.
    fn new(
        table: &'a [i32],
        index_mask: usize,
        step: usize,
        decoded: usize,
        scale: u8,
    ) -> Option<Self> {
        (scale != 0).then_some(Self {
            table,
            index_mask,
            step,
            decoded,
            shift: 11 + scale as u32,
        })
    }

    /// What the matrix adds to the products of row `blki` of the block.
    #[inline(always)]
    fn at(&self, blki: usize) -> i64 {
        let blki_abs = blki + self.decoded;
        let index = self.step * (2 * blki_abs + 1) + blki_abs;

        (self.table[index & self.index_mask] as i64) << self.shift
    }
}

/// [`apply_matrix`] for a matrix that holds still over the access unit: its
/// products, and its dither where it has one.
fn apply_steady_matrix(
    terms: &MatrixTerms,
    rows: &mut [[i32; 16]],
    bypassed_lsb: &[[u8; 16]],
    pmi: usize,
    dest: usize,
    mask: i32,
    dither: Option<Dither<'_>>,
) {
    match dither {
        Some(dither) => by_term_count!(
            terms,
            apply_matrix(terms, rows, bypassed_lsb, pmi, dest, mask, |blki, _| dither
                .at(blki))
        ),
        None => by_term_count!(
            terms,
            apply_matrix(terms, rows, bypassed_lsb, pmi, dest, mask, |_, _| 0)
        ),
    }
}

/// Apply one primitive matrix to every sample row of a block: channel `dest`
/// becomes the sum of the matrix's `N` products and of `extra`, which is given
/// the row's index in the block and the sum of its products with the deltas.
#[inline(always)]
fn apply_matrix<const N: usize>(
    terms: &MatrixTerms,
    rows: &mut [[i32; 16]],
    bypassed_lsb: &[[u8; 16]],
    pmi: usize,
    dest: usize,
    mask: i32,
    extra: impl Fn(usize, i64) -> i64,
) {
    let channel: &[u8; N] = terms.channel[..N].try_into().unwrap();
    let coeff: &[i32; N] = terms.coeff[..N].try_into().unwrap();
    let delta: &[i32; N] = terms.delta[..N].try_into().unwrap();

    for (blki, (row, bypassed_lsb)) in rows.iter_mut().zip(bypassed_lsb).enumerate() {
        let mut acc = 0i64;
        let mut acc_delta = 0i64;

        for i in 0..N {
            let sample = row[(channel[i] & 15) as usize] as i64;

            acc += coeff[i] as i64 * sample;
            acc_delta += delta[i] as i64 * sample;
        }

        acc += extra(blki, acc_delta);

        row[dest] = (((acc >> 18) as i32) & mask) + bypassed_lsb[pmi] as i32;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Filters run at their orders leave the rows and the states that they leave
    /// at full length, and report the same state out of its range.
    #[test]
    fn filters_at_their_orders_match_full_length() {
        let mut seed = 0x1234_5678_9abc_def1u64;
        let mut random = |bits: u32| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed as i64 >> (64 - bits)) as i32
        };
        let (mut in_range, mut out_of_range) = (0, 0);

        for round in 0..45 * 8usize {
            let orders = (round % 9, round / 9 % 5);
            let wide = round % 7 == 0;
            let chi = round % 16;
            let block_size = 8 + (random(16) as usize & 0xFFFF) % 153;
            let residual_bits = if round % 11 == 0 { 24 } else { 16 };

            let filter = Recorrelator {
                fir: core::array::from_fn(|tap| if tap < orders.0 { random(11) } else { 0 }),
                iir: core::array::from_fn(|tap| if tap < orders.1 { random(10) } else { 0 }),
                orders,
                shift: 8 + (random(4) & 7),
                mask: !((1 << (random(3) & 3)) - 1),
            };
            let block_data: Vec<[i32; 16]> = (0..block_size)
                .map(|_| core::array::from_fn(|_| random(residual_bits)))
                .collect();
            let history: [[i32; 8]; 2] =
                core::array::from_fn(|_| core::array::from_fn(|_| random(20)));

            let mut full_history = history;
            let mut full_rows = vec![[0x5a5a5a5a; 16]; block_size];
            let [fir, iir] = &mut full_history.each_mut();
            let full =
                recorrelate_at::<8, 4>(&filter, [fir, iir], &block_data, &mut full_rows, chi, wide);

            let mut history = history;
            let mut rows = vec![[0x5a5a5a5a; 16]; block_size];
            let [fir, iir] = &mut history.each_mut();
            let at_orders = recorrelate(&filter, [fir, iir], &block_data, &mut rows, chi, wide);

            match (&at_orders, &full) {
                (Ok(()), Ok(())) => {
                    assert_eq!(rows, full_rows, "round {round}");
                    assert_eq!(history, full_history, "round {round}");
                    in_range += 1;
                }
                (Err(at_orders), Err(full)) => {
                    assert_eq!(at_orders.to_string(), full.to_string(), "round {round}");
                    out_of_range += 1;
                }
                _ => panic!("round {round}: {at_orders:?}, {full:?} at full length"),
            }
        }

        assert!(
            in_range > 100 && out_of_range > 10,
            "{in_range} {out_of_range}"
        );
    }

    #[test]
    fn shifted_noise_keeps_the_bits_above_a_byte() {
        let mut seed = 100 << 15;

        assert_eq!(noise_31ea(&mut seed, 1)[0], 200);
    }

    #[test]
    fn a_bypassing_matrix_keeps_the_sum_below_the_quantiser_step() {
        let mut state = DecoderState {
            presentation_map: Some(PresentationMap::with_substream_info(0x88, 0)),
            samples_per_au: 40,
            ..Default::default()
        };
        state.effective_presentations[0] = true;

        // Half of channel 0 into channel 1, which has a step of 4.
        let ss = &mut state.substream_state[0];
        ss.restart_sync_word = 0x31EA;
        ss.max_chan = 1;
        ss.max_matrix_chan = 1;
        ss.ch_assign[1] = 1;
        ss.quantiser_step_size[1] = 2;
        ss.primitive_matrices = 1;
        ss.matrix_ch[0] = 1;
        ss.m_coeff[0][0] = 1 << 17;

        let mut block = Block {
            block_data: vec![[0; 16]; 8],
            bypassed_lsb: vec![[0; 16]; 8],
            bypassing: 1,
            ..Default::default()
        };
        block.block_data[0][0] = 6;
        block.bypassed_lsb[0][0] = 1;

        state.decode_multi(&block).unwrap();

        assert_eq!(state.substream_state[0].output_buffer[0][1], 4);
    }

    #[test]
    fn a_presentation_above_the_copy_target_of_a_higher_one_is_decoded() {
        // Presentation 1 is independent and presentation 2 a copy of presentation 0.
        let mut state = DecoderState {
            presentation_map: Some(PresentationMap::with_substream_info(0x18, 0)),
            ..Default::default()
        };

        state
            .update_presentations(&[false, true, true, false])
            .unwrap();

        assert_eq!(state.presentation, 1);
    }
}
