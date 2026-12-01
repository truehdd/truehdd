use anyhow::{Result, bail};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt::Display;
use std::path::Path;
use truehd::structs::oamd::{BedAssignment, ObjectAudioMetadataPayload, SpeakerLabels, Trim};

pub const DAMF_VERSION: &str = "0.5.1";

#[derive(Deserialize, Serialize)]
pub struct Data {
    version: String,
    presentations: Vec<Presentation>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Presentation {
    #[serde(rename = "type")]
    presentation_type: PresentationType,
    simplified: bool,
    metadata: String,
    audio: String,
    offset: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ffoa: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fps: Option<Fps>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sc_number_of_elements: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sc_bed_configuration: Option<VecDisplay<u32>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    creation_tool: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    creation_tool_version: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "downmixType_5to2"
    )]
    downmix_type_5to2: Option<DownmixMode>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "51-to-20_LsRs90degPhaseShift"
    )]
    ls_rs_90_deg_phase_shift: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warp_mode: Option<WarpMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    trim_mode: Option<TrimMode>,
    #[serde(default)]
    bed_instances: Vec<BedInstance>,
    #[serde(default)]
    objects: Vec<Object>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum PresentationType {
    Home,
    Cinema,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize)]
pub enum Fps {
    #[serde(rename = "23.976")]
    R23_976,
    #[serde(rename = "24")]
    R24,
    #[serde(rename = "25")]
    R25,
    #[serde(rename = "29.97")]
    R29_97,
    #[serde(rename = "29.97df")]
    R29_97df,
    #[serde(rename = "30")]
    R30,
}

#[derive(Debug, Deserialize, Serialize)]
enum DownmixMode {
    #[serde(rename = "LoRo_Stereo")]
    LoRoStereo,
    #[serde(rename = "LtRt_ProLogic")]
    LtRtProLogic,
    #[serde(rename = "LtRt_PLII")]
    LtRtPLII,
}

#[derive(Debug, Deserialize, Serialize, Default, Clone, Copy)]
pub enum WarpMode {
    #[default]
    #[serde(rename = "normal")]
    Normal,
    #[serde(rename = "warping")]
    Warping,
    ProLogicIIx,
    LoRo,
}

impl WarpMode {
    fn from_oamd_u8(warp_mode: u8) -> Self {
        match warp_mode {
            1 => Self::Warping,
            2 => Self::ProLogicIIx,
            3 => Self::LoRo,
            _ => Self::Normal,
        }
    }
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "PascalCase")]
struct TrimMode {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    no_surrounds_no_heights: Option<TrimOptions>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    some_surrounds_no_heights: Option<TrimOptions>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    many_surrounds_no_heights: Option<TrimOptions>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    no_surrounds_some_heights: Option<TrimOptions>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    some_surrounds_some_heights: Option<TrimOptions>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    many_surrounds_some_heights: Option<TrimOptions>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    no_surrounds_many_heights: Option<TrimOptions>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    some_surrounds_many_heights: Option<TrimOptions>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    many_surrounds_many_heights: Option<TrimOptions>,
}

impl TrimMode {
    pub fn try_from_oamd(oamd: &ObjectAudioMetadataPayload) -> Option<Self> {
        let Some(trim) = &oamd.trim_element else {
            return None;
        };

        Some(Self {
            no_surrounds_no_heights: TrimOptions::try_from_oamd_trim(&trim.trims[0]),
            some_surrounds_no_heights: TrimOptions::try_from_oamd_trim(&trim.trims[1]),
            many_surrounds_no_heights: TrimOptions::try_from_oamd_trim(&trim.trims[2]),
            no_surrounds_some_heights: TrimOptions::try_from_oamd_trim(&trim.trims[3]),
            some_surrounds_some_heights: TrimOptions::try_from_oamd_trim(&trim.trims[4]),
            many_surrounds_some_heights: TrimOptions::try_from_oamd_trim(&trim.trims[5]),
            no_surrounds_many_heights: TrimOptions::try_from_oamd_trim(&trim.trims[6]),
            some_surrounds_many_heights: TrimOptions::try_from_oamd_trim(&trim.trims[7]),
            many_surrounds_many_heights: TrimOptions::try_from_oamd_trim(&trim.trims[8]),
        })
    }
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct TrimOptions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    center_trim: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    surround_trim: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    height_trim: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    front_back_balance_overhead_floor: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    front_back_balance_listener: Option<f64>,
}

impl TrimOptions {
    pub fn try_from_oamd_trim(trim: &Option<Trim>) -> Option<Self> {
        let Some(trim) = trim else {
            return None;
        };

        // An auto trim carries no coded values; the renderer derives them.
        if trim.b_default_trim {
            return None;
        }

        Some(Self {
            center_trim: trim.trim_centre,
            surround_trim: trim.trim_surround,
            height_trim: trim.trim_height,
            front_back_balance_overhead_floor: trim.bal3d_y_tb,
            front_back_balance_listener: trim.bal3d_y_lis,
        })
    }
}

#[derive(Debug, Deserialize, Serialize)]
struct Channel {
    channel: String,
    #[serde(rename = "ID")]
    id: u32,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Object {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    group_name: Option<String>,
    #[serde(rename = "ID")]
    id: u32,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BedInstance {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    group_name: Option<String>,
    channels: Vec<Channel>,
}

impl BedInstance {
    pub fn to_index_vec(&self) -> Vec<usize> {
        self.channels.iter().map(|x| x.id as usize).collect()
    }

    /// The channel ids of a bed, in the order object audio metadata lists its channels.
    pub fn channel_ids(bed: &BedAssignment) -> Vec<usize> {
        bed.to_index_vec()
            .into_iter()
            .map(|i| match i {
                0..8 => i,
                8..10 => i + 122,
                10..12 => i - 2,
                _ => i + 120,
            })
            .collect()
    }

    pub fn with_oamd_payload(oamd: &ObjectAudioMetadataPayload) -> Vec<Self> {
        oamd.program_assignment
            .bed_assignment
            .iter()
            .map(|bed| BedInstance {
                description: None,
                group_name: None,
                channels: bed
                    .to_index_vec()
                    .iter()
                    .zip(Self::channel_ids(bed))
                    .map(|(&i, id)| Channel {
                        channel: format!("{:?}", SpeakerLabels::from_u8(i as u8).unwrap()),
                        id: id as u32,
                    })
                    .collect(),
            })
            .collect()
    }
}

impl Data {
    pub fn serialize_damf(&self) -> String {
        format_yaml_string(serde_yaml_ng::to_string(self).unwrap())
    }

    pub fn presentations_mut(&mut self) -> &mut Vec<Presentation> {
        &mut self.presentations
    }

    pub fn with_oamd_payload_bed_conform(
        oamd: &ObjectAudioMetadataPayload,
        base_path: &Path,
    ) -> Self {
        let mut data = Self::with_oamd_payload(oamd, base_path);

        if let Some(presentation) = data.presentations.first_mut() {
            presentation.bed_instances = vec![BedInstance {
                description: None,
                group_name: None,
                channels: (0..10)
                    .map(|i| Channel {
                        channel: format!(
                            "{:?}",
                            SpeakerLabels::from_u8(match i {
                                0..8 => i,
                                8..10 => i + 2,
                                _ => unreachable!(),
                            })
                            .unwrap()
                        ),
                        id: i as u32,
                    })
                    .collect(),
            }];
        }

        data
    }

    pub fn with_oamd_payload(oamd: &ObjectAudioMetadataPayload, base_path: &Path) -> Self {
        let presentation_type = PresentationType::Home;

        let base_name = base_path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap();

        // TODO: move elsewhere?
        let bed_instances = BedInstance::with_oamd_payload(oamd);

        let objects = (0..oamd.program_assignment.num_dynamic_objects)
            .map(|i| Object {
                description: None,
                group_name: None,
                id: i as u32 + 10,
            })
            .collect();

        let warp_mode = oamd
            .trim_element
            .as_ref()
            .map(|trim| WarpMode::from_oamd_u8(trim.warp_mode));
        let trim_mode = TrimMode::try_from_oamd(oamd);

        let sc_bed_configuration = oamd
            .program_assignment
            .bed_assignment
            .first()
            .map(|bed| VecDisplay(bed.to_index_vec().iter().map(|i| *i as u32).collect()));

        Self {
            version: DAMF_VERSION.to_string(),
            presentations: vec![Presentation {
                presentation_type,
                simplified: false,
                metadata: format!("{base_name}.atmos.metadata"),
                audio: format!("{base_name}.atmos.audio"),
                offset: 0.0,
                ffoa: None,
                fps: Some(Fps::R24), // TODO: derive
                sc_number_of_elements: None,
                sc_bed_configuration,
                creation_tool: Some(env!("CARGO_PKG_NAME").to_string()),
                creation_tool_version: Some(env!("CARGO_PKG_VERSION").to_string()),
                downmix_type_5to2: None,
                ls_rs_90_deg_phase_shift: None,
                warp_mode,
                trim_mode,
                bed_instances,
                objects,
            }],
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Configuration {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample_rate: Option<u32>,
    pub events: Vec<Event>,
    /// The payload carried no update timing, so it restates what is already in force.
    #[serde(skip)]
    pub restates_current_state: bool,
}

impl Configuration {
    pub fn serialize_events(&mut self, remove_header: bool) -> String {
        if remove_header {
            self.events.retain(|e| e != &Event::default());
            if self.events.is_empty() {
                return String::new();
            }
            self.sample_rate = None;
        }

        let mut yaml_str = serde_yaml_ng::to_string(&self).unwrap();
        let result = if remove_header {
            yaml_str.split_off(8) // remove 'events:\n'
        } else {
            yaml_str
        };

        format_yaml_string(result)
    }

    pub fn with_oamd_payload(
        oamd: &ObjectAudioMetadataPayload,
        sample_rate: u32,
        sample_pos: u64,
    ) -> Result<Self> {
        let object_count = oamd.object_count;
        let Some(object_element) = &oamd.object_element else {
            return Ok(Self {
                sample_rate: Some(sample_rate),
                events: vec![],
                restates_current_state: false,
            });
        };

        let pos_vec = oamd.get_damf_pos();

        let trim_bypass_vec = if let Some(trim) = &oamd.trim_element {
            if trim.b_disable_trim_per_obj {
                trim.b_disable_trim.clone()
            } else if trim.global_trim_mode == 1 {
                vec![true; object_count]
            } else {
                vec![false; object_count]
            }
        } else {
            vec![false; object_count]
        };

        // TODO: implement
        if object_element.md_update_info.num_obj_info_blocks != 1 {
            bail!("multiple update blocks are not supported yet, please submit a sample");
        }

        if oamd.program_assignment.bed_assignment.len() > 1 {
            bail!("multiple bed instances are not supported yet, please submit a sample");
        }

        if oamd.program_assignment.num_isf_objects != 0 {
            bail!("ISF objects are not supported yet, please submit a sample");
        }

        let sample_offset = object_element.md_update_info.sample_offset as u64;
        let restates_current_state = sample_offset == 0
            && object_element
                .md_update_info
                .block_update_info
                .iter()
                .all(|block| block.block_offset_factor_bits == 0 && block.ramp_duration == 0);

        let ramp_duration =
            object_element.md_update_info.block_update_info[0].ramp_duration as usize;

        // OAMD block offsets are measured in 32-sample units.
        let block_offset =
            u64::from(object_element.md_update_info.block_update_info[0].block_offset_factor_bits)
                * 32;
        let sample_pos = sample_pos + sample_offset + block_offset + oamd.evo_sample_offset;

        let mut events = Vec::with_capacity(object_count);

        let bed_index_vec = if let Some(bed) = oamd.program_assignment.bed_assignment.first() {
            bed.to_index_vec()
        } else {
            Vec::new()
        };

        for i in 0..object_count {
            let object_data = &object_element.object_data[i][0];
            let id = if object_data.b_object_in_bed_or_isf {
                let index = bed_index_vec[i];

                // assign unusual bed objects to the end (skip 128 & 129)
                match index {
                    0..8 => index,
                    8..10 => index + 122,
                    10..12 => index - 2,
                    _ => index + 120,
                }
            } else {
                i + 10 - bed_index_vec.len()
            };

            let mut event: Event = Event::with_id(id as u32);
            event.active = Some(!object_data.b_object_not_active);
            event.sample_pos = Some(sample_pos);

            let basic = &object_data.object_basic_info;

            event.importance = Some(basic.object_priority);
            event.gain = Some(basic.gain_string());
            event.ramp_length = Some(ramp_duration as u32);

            if !object_data.b_object_in_bed_or_isf {
                let render = &object_data.object_render_info;

                event.elevation = Some(render.b_enable_elevation);
                event.snap = Some(render.b_object_snap);
                event.pos = Some(VecDisplay(pos_vec[i][0].to_vec()));
                event.zones = Some(Zones::from_u8(render.zone_constraints_idx));

                // size3D does not exist in Atmos
                event.size = Some(render.object_size[0]);

                event.screen_factor = Some(render.screen_factor);
                event.depth_factor = Some(render.depth_factor);

                // Unimplemented, seems in ObjectDescriptionElement
                event.dialog = Some(-1);
                event.music = Some(-1);

                event.binaural_render_mode = Some("undefined".to_string());
            } else {
                event.binaural_render_mode = Some("off".to_string());
            }

            event.trim_bypass = Some(trim_bypass_vec[i]);

            // Unimplemented
            event.head_track_mode = Some("undefined".to_string());

            events.push(event);
        }

        Ok(Self {
            sample_rate: Some(sample_rate),
            events,
            restates_current_state,
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[repr(u8)]
pub enum Zones {
    #[default]
    #[serde(rename = "all")]
    All,
    #[serde(rename = "no back")]
    NoBack,
    #[serde(rename = "no sides")]
    NoSides,
    #[serde(rename = "center back")]
    CenterBack,
    #[serde(rename = "screen only")]
    ScreenOnly,
    #[serde(rename = "surround only")]
    SurroundOnly,
}

impl Zones {
    fn from_u8(value: u8) -> Self {
        match value {
            0 => Zones::All,
            1 => Zones::NoBack,
            2 => Zones::NoSides,
            3 => Zones::CenterBack,
            4 => Zones::ScreenOnly,
            5 => Zones::SurroundOnly,
            _ => Zones::All, // Default case
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Event {
    #[serde(default, skip_serializing_if = "Option::is_none", rename = "ID")]
    id: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sample_pos: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    active: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pos: Option<VecDisplay<f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    snap: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    elevation: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    zones: Option<Zones>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    size: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none", rename = "size3D")]
    size_3d: Option<VecDisplay<f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    decorr: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    importance: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    gain: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ramp_length: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    trim_bypass: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    dialog: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    music: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    screen_factor: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    depth_factor: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    head_track_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    binaural_render_mode: Option<String>,
}

impl Event {
    pub fn with_id(id: u32) -> Self {
        Self {
            id: Some(id),
            ..Default::default()
        }
    }

    fn diff(&self, b: &Self) -> Self {
        let mut out = Self::default();

        macro_rules! diff {
            ($($f:ident),* $(,)?) => {
                $(
                    if self.$f != b.$f {
                        out.$f = b.$f.clone();
                    } else {
                        out.$f = None;
                    }
                )*
            };
        }

        diff!(
            active,
            pos,
            snap,
            elevation,
            zones,
            size,
            size_3d,
            decorr,
            importance,
            gain,
            ramp_length,
            trim_bypass,
            dialog,
            music,
            screen_factor,
            depth_factor,
            head_track_mode,
            binaural_render_mode
        );

        if out != Self::default() {
            out.id = b.id;
            out.sample_pos = b.sample_pos;
        }

        out
    }

    pub fn compare_event_vectors(events1: &[Event], events2: &[Event]) -> Vec<Event> {
        events1
            .iter()
            .zip(events2)
            .map(|(event1, event2)| event1.diff(event2))
            .collect()
    }

    /// A payload that restates values already in force zeroes its timing, which leaves the ramp as
    /// the only field that moved. A ramp to values that did not change is not an event.
    pub fn drop_re_asserted_ramps(events: &mut [Event]) {
        for event in events.iter_mut() {
            let mut rest = event.clone();
            rest.id = None;
            rest.sample_pos = None;
            rest.ramp_length = None;

            if event.ramp_length == Some(0) && rest == Event::default() {
                *event = Event::default();
            }
        }
    }
}

#[derive(Default, Debug, Clone, PartialEq)]
struct VecDisplay<T>(Vec<T>);

impl<T> Serialize for VecDisplay<T>
where
    T: Display,
{
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        use std::fmt::Write;

        let mut result = String::with_capacity(self.0.len() * 8 + 2); // Pre-allocate
        result.push('[');

        for (i, item) in self.0.iter().enumerate() {
            if i > 0 {
                result.push_str(", ");
            }
            write!(result, "{item}").unwrap();
        }
        result.push(']');

        serializer.collect_str(&result)
    }
}

impl<'de, T> Deserialize<'de> for VecDisplay<T>
where
    T: Deserialize<'de>,
{
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let vec: Vec<T> = Vec::deserialize(deserializer)?;
        Ok(VecDisplay(vec))
    }
}

/// Reindents serializer output to the DAMF layout: twice the indentation,
/// with list markers offset from their parent key. Only leading whitespace
/// and quoting are rewritten, never the content of a value.
fn format_yaml_string(yaml_str: String) -> String {
    let mut out = String::with_capacity(yaml_str.len() * 2);

    for line in yaml_str.lines() {
        let indent = line.len() - line.trim_start_matches(' ').len();
        let (marker, content) = match line[indent..].strip_prefix("- ") {
            Some(content) => ("- ", content),
            None => ("", &line[indent..]),
        };

        for _ in 0..indent * 2 + marker.len() {
            out.push(' ');
        }
        out.push_str(marker);

        match content
            .split_once(": ")
            .map(|(key, value)| (key, bare_scalar(value)))
        {
            Some((key, Some(value))) => {
                out.push_str(key);
                out.push_str(": ");
                out.push_str(value);
            }
            _ => out.push_str(content),
        }

        out.push('\n');
    }

    out
}

/// Unquotes values the serializer only quoted because they look like a
/// number or a sequence of numbers, which DAMF expects bare. Everything
/// else keeps its quoting so paths containing spaces, quotes or colons
/// survive as written.
fn bare_scalar(value: &str) -> Option<&str> {
    let inner = value
        .strip_prefix('\'')
        .and_then(|value| value.strip_suffix('\''))?;

    let is_sequence = inner
        .strip_prefix('[')
        .and_then(|inner| inner.strip_suffix(']'))
        .is_some_and(|items| {
            items.trim().is_empty() || items.split(',').all(|item| is_number(item.trim()))
        });

    (is_number(inner) || is_sequence).then_some(inner)
}

fn is_number(text: &str) -> bool {
    let digits = text.strip_prefix('-').unwrap_or(text);
    let (integer, fraction) = match digits.split_once('.') {
        Some((integer, fraction)) => (integer, Some(fraction)),
        None => (digits, None),
    };

    !integer.is_empty()
        && integer.bytes().all(|b| b.is_ascii_digit())
        && fraction.is_none_or(|fraction| {
            !fraction.is_empty() && fraction.bytes().all(|b| b.is_ascii_digit())
        })
}

#[test]
fn roundtrip() {
    let yaml_data = format!(
        r#"version: {DAMF_VERSION}
presentations:
  - type: home
    simplified: false
    metadata: Natures  -  Fury.atmos.metadata
    audio: Natures  -  Fury.atmos.audio
    offset: 3598.0
    ffoa: 3600.0
    fps: 24
    scNumberOfElements: 14
    scBedConfiguration: [3]
    creationTool: Dolby Atmos Conversion Tool
    creationToolVersion: 2.1.0
    downmixType_5to2: LoRo_Stereo
    51-to-20_LsRs90degPhaseShift: false
    warpMode: LoRo
    trimMode:
        NoSurroundsNoHeights:
            surroundTrim: -0.75
        SomeSurroundsNoHeights:
            surroundTrim: -1.5
        ManySurroundsNoHeights:
            surroundTrim: -3.0
        NoSurroundsSomeHeights:
            surroundTrim: -4.5
        SomeSurroundsSomeHeights:
            surroundTrim: -6.0
        ManySurroundsSomeHeights:
            surroundTrim: -7.5
        NoSurroundsManyHeights:
            surroundTrim: -9.0
        SomeSurroundsManyHeights:
            surroundTrim: -10.5
        ManySurroundsManyHeights:
            surroundTrim: -12.0
    bedInstances:
      - description: Composite Bed
        groupName: Comp Bed
        channels:
          - channel: L
            ID: 0
          - channel: R
            ID: 1
          - channel: C
            ID: 2
          - channel: LFE
            ID: 3
          - channel: Lss
            ID: 4
          - channel: Rss
            ID: 5
          - channel: Lrs
            ID: 6
          - channel: Rrs
            ID: 7
          - channel: Lts
            ID: 8
          - channel: Rts
            ID: 9
    objects:
      - groupName: Dialog
        ID: 10
      - description: Dialog Object 2
        groupName: Dialog
        ID: 11
      - description: Dialog Object 3
        groupName: Dialog
        ID: 12
"#
    );

    let data: Data = serde_yaml_ng::from_str(&yaml_data).unwrap();
    let string = format_yaml_string(serde_yaml_ng::to_string(&data).unwrap());

    assert_eq!(yaml_data, string);
}

/// An OAMD payload carrying a trim element, which these tests need and the parser crate keeps
/// to itself.
#[cfg(test)]
const TEST_DATA_TRIM: &[u8] = &[
    0x1F, 0x88, 0x4B, 0x80, 0x00, 0xA2, 0x70, 0x00, 0x80, 0x40, 0xE4, 0x0B, 0x40, 0x81, 0xDF, 0x02,
    0x01, 0x03, 0x80, 0xFC, 0x02, 0x07, 0xD4, 0x5A, 0x04, 0x0F, 0xF0, 0x10, 0x08, 0x1C, 0x0F, 0xA0,
    0x10, 0x38, 0x00, 0x7C, 0x20, 0x7F, 0x9F, 0x80, 0x40, 0xFF, 0x7D, 0x00, 0x81, 0xFE, 0x03, 0xE1,
    0x03, 0x81, 0xF7, 0xC2, 0x07, 0xFB, 0xEF, 0x84, 0x0E, 0x00, 0x10, 0x08, 0x1C, 0x00, 0x20, 0x10,
    0x02, 0xB2, 0x20, 0xCC, 0xE6, 0xAB, 0xEF, 0x0C, 0xED, 0x0D, 0x29, 0x86, 0x85, 0x80,
];

/// A program of objects alone has no bed assignment, and its objects are numbered from
/// 10 as they are past a bed.
#[test]
fn a_program_without_a_bed_is_described() {
    let mut oamd = ObjectAudioMetadataPayload::read(TEST_DATA_TRIM).unwrap();
    oamd.program_assignment.bed_assignment.clear();
    for object in &mut oamd.object_element.as_mut().unwrap().object_data {
        object[0].b_object_in_bed_or_isf = false;
    }

    let configuration = Configuration::with_oamd_payload(&oamd, 48000, 0).unwrap();

    assert_eq!(configuration.events[0].id, Some(10));
}

#[test]
fn damf() {
    let test_str = format!(
        r#"version: {DAMF_VERSION}
presentations:
  - type: home
    simplified: false
    metadata: test  -  output.atmos.metadata
    audio: test  -  output.atmos.audio
    offset: 0.0
    fps: 24
    scBedConfiguration: [3]
    creationTool: truehdd
    creationToolVersion: {}
    warpMode: ProLogicIIx
    trimMode:
        NoSurroundsNoHeights:
            surroundTrim: -3.0
            heightTrim: -4.5
        SomeSurroundsNoHeights:
            surroundTrim: -9.0
            frontBackBalanceOverheadFloor: 1.0
            frontBackBalanceListener: -1.0
        ManySurroundsNoHeights:
            surroundTrim: -4.5
            heightTrim: -3.0
        SomeSurroundsSomeHeights:
            surroundTrim: -7.5
            heightTrim: -0.75
        SomeSurroundsManyHeights:
            surroundTrim: -6.0
            heightTrim: -1.5
    bedInstances:
      - channels:
          - channel: LFE
            ID: 3
    objects:
      - ID: 10
      - ID: 11
      - ID: 12
      - ID: 13
      - ID: 14
      - ID: 15
      - ID: 16
      - ID: 17
      - ID: 18
      - ID: 19
      - ID: 20
      - ID: 21
      - ID: 22
      - ID: 23
      - ID: 24
"#,
        env!("CARGO_PKG_VERSION")
    );

    let oamd = ObjectAudioMetadataPayload::read(TEST_DATA_TRIM).unwrap();
    let data = Data::with_oamd_payload(&oamd, Path::new("test  -  output"));
    let yaml_str = serde_yaml_ng::to_string(&data).unwrap();

    assert_eq!(test_str, format_yaml_string(yaml_str));
}

#[test]
fn preserves_pathological_file_names() {
    let oamd = ObjectAudioMetadataPayload::read(TEST_DATA_TRIM).unwrap();

    for base_name in [
        "audio  -  output",
        "it's a file",
        "'quoted'",
        "weird: name #x",
        "  leading",
        "[3]",
        "24",
    ] {
        let serialized = Data::with_oamd_payload(&oamd, Path::new(base_name)).serialize_damf();
        let parsed: Data = serde_yaml_ng::from_str(&serialized)
            .unwrap_or_else(|e| panic!("{base_name:?} produced invalid YAML: {e}\n{serialized}"));
        let presentation = &parsed.presentations[0];

        assert_eq!(
            presentation.metadata,
            format!("{base_name}.atmos.metadata"),
            "metadata reference does not match the file written for {base_name:?}"
        );
        assert_eq!(
            presentation.audio,
            format!("{base_name}.atmos.audio"),
            "audio reference does not match the file written for {base_name:?}"
        );
    }
}

#[test]
fn keeps_damf_bare_values() {
    let oamd = ObjectAudioMetadataPayload::read(TEST_DATA_TRIM).unwrap();
    let serialized = Data::with_oamd_payload(&oamd, Path::new("test")).serialize_damf();

    assert!(serialized.contains("\n    fps: 24\n"), "{serialized}");
    assert!(
        serialized.contains("\n    scBedConfiguration: [3]\n"),
        "{serialized}"
    );

    let events = Configuration::with_oamd_payload(&oamd, 48000, 0)
        .unwrap()
        .serialize_events(false);
    assert!(events.contains("\n    gain: 0\n"), "{events}");
}

/// An encoder that has no fresh metadata for a while re-asserts the last payload it sent, with
/// the timing zeroed. The values are unchanged, so it says nothing new, and it must not turn
/// into an event: the source never had one there.
#[test]
fn a_re_asserted_payload_writes_no_event() {
    let oamd = ObjectAudioMetadataPayload::read(TEST_DATA_TRIM).unwrap();
    let first = Configuration::with_oamd_payload(&oamd, 48000, 0).unwrap();

    let mut repeat = oamd.clone();
    let update = &mut repeat.object_element.as_mut().unwrap().md_update_info;
    update.sample_offset = 0;
    for block in update.block_update_info.iter_mut() {
        block.block_offset_factor_bits = 0;
        block.ramp_duration = 0;
    }

    let mut later = Configuration::with_oamd_payload(&repeat, 48000, 5120).unwrap();
    assert!(later.restates_current_state);

    let mut events = Event::compare_event_vectors(&first.events, &later.events);
    Event::drop_re_asserted_ramps(&mut events);
    later.events = events;

    assert_eq!(
        later.serialize_events(true),
        "",
        "a re-assert of the same values is not an event"
    );
}

/// The re-assert rule keys on the values being unchanged, so a payload that zeroes its timing
/// and moves an object is still an event.
#[test]
fn a_re_asserted_payload_still_reports_a_move() {
    let oamd = ObjectAudioMetadataPayload::read(TEST_DATA_TRIM).unwrap();
    let first = Configuration::with_oamd_payload(&oamd, 48000, 0).unwrap();

    let mut repeat = oamd.clone();
    let object_element = repeat.object_element.as_mut().unwrap();

    let update = &mut object_element.md_update_info;
    update.sample_offset = 0;
    for block in update.block_update_info.iter_mut() {
        block.block_offset_factor_bits = 0;
        block.ramp_duration = 0;
    }

    let render = &mut object_element.object_data[1][0].object_render_info;
    render.pos3d = [0.25, 0.75, 0.5];

    let mut later = Configuration::with_oamd_payload(&repeat, 48000, 5120).unwrap();
    let mut events = Event::compare_event_vectors(&first.events, &later.events);
    Event::drop_re_asserted_ramps(&mut events);
    later.events = events;

    let written = later.serialize_events(true);
    assert!(written.contains("pos: [-0.5, -0.5, 0.5]"), "{written}");
    assert!(written.contains("samplePos: 5120"), "{written}");
}

#[test]
fn damf_timestamp_includes_block_offset() {
    let mut oamd = ObjectAudioMetadataPayload::read(TEST_DATA_TRIM).unwrap();
    oamd.evo_sample_offset = 7;
    let update = &mut oamd.object_element.as_mut().unwrap().md_update_info;
    update.sample_offset = 16;
    update.block_update_info[0].block_offset_factor_bits = 1;

    let config = Configuration::with_oamd_payload(&oamd, 48000, 3040).unwrap();
    assert!(
        config
            .events
            .iter()
            .all(|event| event.sample_pos == Some(3095))
    );
}
