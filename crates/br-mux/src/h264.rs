//! H.264 bitstream helpers: Annex B framing, parameter sets, SPS parsing and
//! the `avcC` record that MP4 needs. Pure Rust, no OS dependency.
//!
//! The SPS parser reads what the pipeline must be able to check in the
//! bitstream itself, not only in encoder settings: coded size, profile and
//! level, colour description (VUI) and frame reordering.

/// NAL unit types used here.
pub mod nal {
    pub const SLICE: u8 = 1;
    pub const IDR: u8 = 5;
    pub const SEI: u8 = 6;
    pub const SPS: u8 = 7;
    pub const PPS: u8 = 8;
    pub const AUD: u8 = 9;
}

/// Splits an Annex B stream into NAL units (without start codes).
pub fn nal_units(annex_b: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut rest = annex_b;
    std::iter::from_fn(move || {
        let start = find_start_code(rest)?;
        let payload = &rest[start..];
        let end = find_start_code_position(payload).unwrap_or(payload.len());
        // A 4-byte start code leaves a trailing zero on the previous unit.
        let mut unit = &payload[..end];
        while let [head @ .., 0] = unit {
            unit = head;
        }
        rest = &payload[end..];
        Some(unit)
    })
    .filter(|u| !u.is_empty())
}

/// Index just past the first start code (`00 00 01`).
fn find_start_code(data: &[u8]) -> Option<usize> {
    find_start_code_position(data).map(|p| p + 3)
}

fn find_start_code_position(data: &[u8]) -> Option<usize> {
    data.windows(3).position(|w| w == [0, 0, 1])
}

pub fn nal_type(unit: &[u8]) -> Option<u8> {
    unit.first().map(|b| b & 0x1F)
}

/// True if the access unit contains an IDR slice.
pub fn is_idr(annex_b: &[u8]) -> bool {
    nal_units(annex_b).any(|u| nal_type(u) == Some(nal::IDR))
}

/// First SPS and PPS of an access unit, if both are present.
pub fn parameter_sets(annex_b: &[u8]) -> Option<(&[u8], &[u8])> {
    let sps = nal_units(annex_b).find(|u| nal_type(u) == Some(nal::SPS))?;
    let pps = nal_units(annex_b).find(|u| nal_type(u) == Some(nal::PPS))?;
    Some((sps, pps))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColourDescription {
    pub full_range: bool,
    pub primaries: u8,
    pub transfer: u8,
    pub matrix: u8,
}

impl ColourDescription {
    /// ITU-T H.264 Table E-3 to E-5 code points.
    pub const BT709_LIMITED: Self = Self {
        full_range: false,
        primaries: 1,
        transfer: 1,
        matrix: 1,
    };
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sps {
    pub profile_idc: u8,
    pub constraint_flags: u8,
    pub level_idc: u8,
    pub chroma_format_idc: u32,
    pub bit_depth_luma: u32,
    pub bit_depth_chroma: u32,
    /// Display size after cropping.
    pub width: u32,
    pub height: u32,
    pub frame_mbs_only: bool,
    /// From the VUI, when the encoder wrote it.
    pub colour: Option<ColourDescription>,
    /// From the VUI bitstream restriction. Zero means no B-frame reordering.
    pub max_num_reorder_frames: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BitstreamError {
    #[error("bitstream ended early")]
    Truncated,
    #[error("not an SPS NAL unit")]
    NotSps,
    #[error("unsupported SPS: {0}")]
    Unsupported(&'static str),
}

/// Parses a sequence parameter set (with its NAL header byte).
pub fn parse_sps(unit: &[u8]) -> Result<Sps, BitstreamError> {
    if nal_type(unit) != Some(nal::SPS) {
        return Err(BitstreamError::NotSps);
    }
    let rbsp = unescape(&unit[1..]);
    let mut r = BitReader::new(&rbsp);

    let profile_idc = r.u8()?;
    let constraint_flags = r.u8()?;
    let level_idc = r.u8()?;
    r.ue()?; // seq_parameter_set_id

    let (mut chroma_format_idc, mut bit_depth_luma, mut bit_depth_chroma) = (1, 8, 8);
    let mut separate_colour_plane = false;
    if matches!(
        profile_idc,
        100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135
    ) {
        chroma_format_idc = r.ue()?;
        if chroma_format_idc == 3 {
            separate_colour_plane = r.flag()?;
        }
        bit_depth_luma = r.ue()? + 8;
        bit_depth_chroma = r.ue()? + 8;
        r.flag()?; // qpprime_y_zero_transform_bypass_flag
        if r.flag()? {
            let lists = if chroma_format_idc == 3 { 12 } else { 8 };
            for i in 0..lists {
                if r.flag()? {
                    skip_scaling_list(&mut r, if i < 6 { 16 } else { 64 })?;
                }
            }
        }
    }

    r.ue()?; // log2_max_frame_num_minus4
    match r.ue()? {
        0 => {
            r.ue()?; // log2_max_pic_order_cnt_lsb_minus4
        }
        1 => {
            r.flag()?; // delta_pic_order_always_zero_flag
            r.se()?; // offset_for_non_ref_pic
            r.se()?; // offset_for_top_to_bottom_field
            for _ in 0..r.ue()? {
                r.se()?;
            }
        }
        _ => {}
    }
    r.ue()?; // max_num_ref_frames
    r.flag()?; // gaps_in_frame_num_value_allowed_flag
    let width_mbs = r.ue()? + 1;
    let height_map_units = r.ue()? + 1;
    let frame_mbs_only = r.flag()?;
    if !frame_mbs_only {
        r.flag()?; // mb_adaptive_frame_field_flag
    }
    r.flag()?; // direct_8x8_inference_flag

    let mut width = width_mbs * 16;
    let mut height = height_map_units * 16 * if frame_mbs_only { 1 } else { 2 };
    if r.flag()? {
        let (left, right, top, bottom) = (r.ue()?, r.ue()?, r.ue()?, r.ue()?);
        let chroma_array_type = if separate_colour_plane { 0 } else { chroma_format_idc };
        let (sub_w, sub_h) = match chroma_array_type {
            1 => (2, 2),
            2 => (2, 1),
            _ => (1, 1),
        };
        let crop_x = if chroma_array_type == 0 { 1 } else { sub_w };
        let crop_y = (if chroma_array_type == 0 { 1 } else { sub_h }) * if frame_mbs_only { 1 } else { 2 };
        width = width
            .checked_sub(crop_x * (left + right))
            .ok_or(BitstreamError::Unsupported("crop wider than frame"))?;
        height = height
            .checked_sub(crop_y * (top + bottom))
            .ok_or(BitstreamError::Unsupported("crop taller than frame"))?;
    }

    let (colour, max_num_reorder_frames) = if r.flag()? { parse_vui(&mut r)? } else { (None, None) };

    Ok(Sps {
        profile_idc,
        constraint_flags,
        level_idc,
        chroma_format_idc,
        bit_depth_luma,
        bit_depth_chroma,
        width,
        height,
        frame_mbs_only,
        colour,
        max_num_reorder_frames,
    })
}

fn parse_vui(r: &mut BitReader<'_>) -> Result<(Option<ColourDescription>, Option<u32>), BitstreamError> {
    if r.flag()? {
        // aspect_ratio_info_present_flag
        if r.u8()? == 255 {
            r.bits(16)?; // sar_width
            r.bits(16)?; // sar_height
        }
    }
    if r.flag()? {
        r.flag()?; // overscan_appropriate_flag
    }
    let mut colour = None;
    if r.flag()? {
        r.bits(3)?; // video_format
        let full_range = r.flag()?;
        let (mut primaries, mut transfer, mut matrix) = (2, 2, 2); // "unspecified"
        if r.flag()? {
            primaries = r.u8()?;
            transfer = r.u8()?;
            matrix = r.u8()?;
        }
        colour = Some(ColourDescription {
            full_range,
            primaries,
            transfer,
            matrix,
        });
    }
    if r.flag()? {
        r.ue()?; // chroma_sample_loc_type_top_field
        r.ue()?; // chroma_sample_loc_type_bottom_field
    }
    if r.flag()? {
        r.bits(32)?; // num_units_in_tick
        r.bits(32)?; // time_scale
        r.flag()?; // fixed_frame_rate_flag
    }
    let nal_hrd = r.flag()?;
    if nal_hrd {
        skip_hrd(r)?;
    }
    let vcl_hrd = r.flag()?;
    if vcl_hrd {
        skip_hrd(r)?;
    }
    if nal_hrd || vcl_hrd {
        r.flag()?; // low_delay_hrd_flag
    }
    r.flag()?; // pic_struct_present_flag
    let mut reorder = None;
    if r.flag()? {
        r.flag()?; // motion_vectors_over_pic_boundaries_flag
        r.ue()?; // max_bytes_per_pic_denom
        r.ue()?; // max_bits_per_mb_denom
        r.ue()?; // log2_max_mv_length_horizontal
        r.ue()?; // log2_max_mv_length_vertical
        reorder = Some(r.ue()?);
        r.ue()?; // max_dec_frame_buffering
    }
    Ok((colour, reorder))
}

fn skip_hrd(r: &mut BitReader<'_>) -> Result<(), BitstreamError> {
    let cpb_cnt = r.ue()? + 1;
    r.bits(4)?; // bit_rate_scale
    r.bits(4)?; // cpb_size_scale
    for _ in 0..cpb_cnt {
        r.ue()?;
        r.ue()?;
        r.flag()?;
    }
    r.bits(20)?; // four 5-bit length fields
    Ok(())
}

fn skip_scaling_list(r: &mut BitReader<'_>, size: usize) -> Result<(), BitstreamError> {
    let (mut last, mut next) = (8i64, 8i64);
    for _ in 0..size {
        if next != 0 {
            next = (last + r.se()? + 256).rem_euclid(256);
        }
        if next != 0 {
            last = next;
        }
    }
    Ok(())
}

/// Removes emulation prevention bytes (`00 00 03` → `00 00`).
fn unescape(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut zeros = 0;
    for &b in data {
        if zeros >= 2 && b == 3 {
            zeros = 0;
            continue;
        }
        zeros = if b == 0 { zeros + 1 } else { 0 };
        out.push(b);
    }
    out
}

struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn flag(&mut self) -> Result<bool, BitstreamError> {
        let byte = self.data.get(self.pos / 8).ok_or(BitstreamError::Truncated)?;
        let bit = (byte >> (7 - self.pos % 8)) & 1;
        self.pos += 1;
        Ok(bit == 1)
    }

    fn bits(&mut self, n: u32) -> Result<u32, BitstreamError> {
        (0..n).try_fold(0u32, |acc, _| Ok((acc << 1) | u32::from(self.flag()?)))
    }

    fn u8(&mut self) -> Result<u8, BitstreamError> {
        u8::try_from(self.bits(8)?).map_err(|_| BitstreamError::Truncated)
    }

    /// Unsigned Exp-Golomb.
    fn ue(&mut self) -> Result<u32, BitstreamError> {
        let mut zeros = 0;
        while !self.flag()? {
            zeros += 1;
            if zeros > 31 {
                return Err(BitstreamError::Unsupported("Exp-Golomb value over 32 bits"));
            }
        }
        Ok((1u32 << zeros) - 1 + self.bits(zeros)?)
    }

    /// Signed Exp-Golomb.
    fn se(&mut self) -> Result<i64, BitstreamError> {
        let k = i64::from(self.ue()?);
        Ok(if k % 2 == 1 { (k + 1) / 2 } else { -(k / 2) })
    }
}

/// `AVCDecoderConfigurationRecord` (ISO/IEC 14496-15) for an MP4 `avcC` box,
/// with 4-byte NAL length prefixes.
pub fn avc_decoder_configuration_record(sps: &[u8], pps: &[u8]) -> Result<Vec<u8>, BitstreamError> {
    let info = parse_sps(sps)?;
    let len16 = |n: usize| u16::try_from(n).map_err(|_| BitstreamError::Unsupported("parameter set over 64 KiB"));
    let mut out = vec![
        1,
        info.profile_idc,
        info.constraint_flags,
        info.level_idc,
        0xFC | 3,
        0xE0 | 1,
    ];
    out.extend_from_slice(&len16(sps.len())?.to_be_bytes());
    out.extend_from_slice(sps);
    out.push(1);
    out.extend_from_slice(&len16(pps.len())?.to_be_bytes());
    out.extend_from_slice(pps);
    if matches!(info.profile_idc, 100 | 110 | 122 | 144) {
        let low_bits = |v: u32, mask: u8| u8::try_from(v).map(|v| v & mask).unwrap_or(mask);
        out.push(0xFC | low_bits(info.chroma_format_idc, 0x03));
        out.push(0xF8 | low_bits(info.bit_depth_luma - 8, 0x07));
        out.push(0xF8 | low_bits(info.bit_depth_chroma - 8, 0x07));
        out.push(0); // numOfSequenceParameterSetExt
    }
    Ok(out)
}

/// Converts an Annex B access unit to 4-byte length-prefixed NAL units (MP4
/// sample format), dropping access unit delimiters.
pub fn annex_b_to_length_prefixed(annex_b: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(annex_b.len() + 16);
    for unit in nal_units(annex_b).filter(|u| nal_type(u) != Some(nal::AUD)) {
        let len = u32::try_from(unit.len()).unwrap_or(u32::MAX);
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(unit);
    }
    out
}

/// The parameter sets of an `avcC` record, as NAL units, and the size of
/// the samples' NAL length prefixes (1, 2 or 4 bytes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AvcConfig {
    pub sps: Vec<Vec<u8>>,
    pub pps: Vec<Vec<u8>>,
    pub length_size: usize,
}

impl AvcConfig {
    /// Parses an `AVCDecoderConfigurationRecord` (ISO/IEC 14496-15).
    pub fn parse(avcc: &[u8]) -> Result<Self, BitstreamError> {
        fn take<'a>(avcc: &'a [u8], at: &mut usize, n: usize) -> Result<&'a [u8], BitstreamError> {
            let bytes = avcc.get(*at..*at + n).ok_or(BitstreamError::Truncated)?;
            *at += n;
            Ok(bytes)
        }
        fn sets(avcc: &[u8], at: &mut usize, count: usize) -> Result<Vec<Vec<u8>>, BitstreamError> {
            (0..count)
                .map(|_| {
                    let len = take(avcc, at, 2)?;
                    let len = usize::from(u16::from_be_bytes([len[0], len[1]]));
                    take(avcc, at, len).map(<[u8]>::to_vec)
                })
                .collect()
        }
        let mut at = 0;
        let header = take(avcc, &mut at, 5)?;
        if header[0] != 1 {
            return Err(BitstreamError::Unsupported("avcC version other than 1"));
        }
        let length_size = usize::from(header[4] & 0x03) + 1;
        if length_size == 3 {
            return Err(BitstreamError::Unsupported("3-byte NAL length prefixes"));
        }
        let sps_count = usize::from(take(avcc, &mut at, 1)?[0] & 0x1F);
        let sps = sets(avcc, &mut at, sps_count)?;
        let pps_count = usize::from(take(avcc, &mut at, 1)?[0]);
        let pps = sets(avcc, &mut at, pps_count)?;
        if sps.is_empty() || pps.is_empty() {
            return Err(BitstreamError::Unsupported("avcC without SPS or PPS"));
        }
        Ok(Self { sps, pps, length_size })
    }

    /// SPS then PPS, with start codes: what a decoder needs before a keyframe.
    pub fn annex_b_parameter_sets(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for unit in self.sps.iter().chain(&self.pps) {
            out.extend_from_slice(&[0, 0, 0, 1]);
            out.extend_from_slice(unit);
        }
        out
    }
}

/// Converts an MP4 sample (NAL units with `length_size`-byte big-endian
/// length prefixes) to Annex B, appending to `out`.
pub fn length_prefixed_to_annex_b(sample: &[u8], length_size: usize, out: &mut Vec<u8>) -> Result<(), BitstreamError> {
    let mut rest = sample;
    while !rest.is_empty() {
        let prefix = rest.get(..length_size).ok_or(BitstreamError::Truncated)?;
        let len = prefix.iter().fold(0usize, |acc, b| (acc << 8) | usize::from(*b));
        let unit = rest
            .get(length_size..length_size + len)
            .ok_or(BitstreamError::Truncated)?;
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(unit);
        rest = &rest[length_size + len..];
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn avcc_and_samples_round_trip_to_annex_b() {
        let pps = [0x68, 0xEB, 0xC3, 0xCB, 0x22, 0xC0];
        let avcc = avc_decoder_configuration_record(SPS_1080P, &pps).unwrap();
        let config = AvcConfig::parse(&avcc).unwrap();
        assert_eq!(config.sps, vec![SPS_1080P.to_vec()]);
        assert_eq!(config.pps, vec![pps.to_vec()]);
        assert_eq!(config.length_size, 4);

        let annex_b = [0, 0, 0, 1, 0x65, 0x88, 0x84, 0, 0, 0, 1, 0x06, 0x05];
        let sample = annex_b_to_length_prefixed(&annex_b);
        let mut back = Vec::new();
        length_prefixed_to_annex_b(&sample, 4, &mut back).unwrap();
        assert_eq!(back, annex_b);
        assert!(length_prefixed_to_annex_b(&sample[..sample.len() - 1], 4, &mut back).is_err());
        // High profile: 4 extension bytes end the record; cut into the PPS.
        assert!(AvcConfig::parse(&avcc[..avcc.len() - 6]).is_err());
    }

    /// SPS and PPS written by ffmpeg/libx264 (`-profile:v high -level 4.0 -bf 0
    /// -colorspace bt709 -color_range tv`), 1920x1080. ffprobe reports for this
    /// stream: High, level 40, tv range, bt709 matrix, primaries and transfer
    /// unknown (not written by x264 with these options), has_b_frames=0.
    const SPS_1080P: &[u8] = &[
        0x67, 0x64, 0x00, 0x28, 0xAC, 0xB2, 0x00, 0xF0, 0x04, 0x4F, 0xCB, 0x80, 0xB5, 0x02, 0x02, 0x01, 0x40, 0x00,
        0x00, 0x03, 0x00, 0x40, 0x00, 0x00, 0x1E, 0x03, 0xC6, 0x0C, 0x92,
    ];
    const PPS_1080P: &[u8] = &[0x68, 0xEB, 0xC3, 0xCB, 0x22, 0xC0];

    #[test]
    fn splits_annex_b_with_three_and_four_byte_start_codes() {
        let stream = [
            0, 0, 0, 1, 0x09, 0xF0, 0, 0, 1, 0x67, 0x42, 0, 0, 0, 1, 0x68, 0xCE, 0, 0, 1, 0x65, 0x88,
        ];
        let units: Vec<&[u8]> = nal_units(&stream).collect();
        assert_eq!(
            units,
            vec![&[0x09, 0xF0][..], &[0x67, 0x42], &[0x68, 0xCE], &[0x65, 0x88]]
        );
        assert!(is_idr(&stream));
        assert_eq!(parameter_sets(&stream), Some((&[0x67, 0x42][..], &[0x68, 0xCE][..])));
        assert_eq!(annex_b_to_length_prefixed(&stream)[..6], [0, 0, 0, 2, 0x67, 0x42]);
    }

    #[test]
    fn unescapes_emulation_prevention() {
        assert_eq!(unescape(&[0, 0, 3, 1, 0, 0, 3, 0, 3]), vec![0, 0, 1, 0, 0, 0, 3]);
    }

    #[test]
    fn exp_golomb() {
        // 1 | 010 | 011 | 00100 | 00101  =  0, 1, 2, 3, 4
        let data = [0b1010_0110, 0b0100_0010, 0b1000_0000];
        let mut r = BitReader::new(&data);
        assert_eq!(
            [r.ue(), r.ue(), r.ue(), r.ue(), r.ue()],
            [Ok(0), Ok(1), Ok(2), Ok(3), Ok(4)]
        );
        let mut r = BitReader::new(&[0b0100_1100]);
        assert_eq!((r.se(), r.se()), (Ok(1), Ok(-1)));
    }

    #[test]
    fn parses_a_real_sps() {
        let sps = parse_sps(SPS_1080P).unwrap();
        assert_eq!((sps.profile_idc, sps.level_idc), (100, 40));
        assert_eq!((sps.width, sps.height), (1920, 1080));
        assert_eq!(sps.chroma_format_idc, 1);
        // Same values as ffprobe: limited range, BT.709 matrix, primaries and transfer unspecified (2).
        let expected = ColourDescription {
            full_range: false,
            primaries: 2,
            transfer: 2,
            matrix: 1,
        };
        assert_eq!(sps.colour, Some(expected));
        assert_eq!(sps.max_num_reorder_frames, Some(0));
    }

    #[test]
    fn builds_avcc() {
        let pps = PPS_1080P;
        let avcc = avc_decoder_configuration_record(SPS_1080P, pps).unwrap();
        assert_eq!(&avcc[..6], &[1, 0x64, 0x00, 0x28, 0xFF, 0xE1]);
        assert_eq!(u16::from_be_bytes([avcc[6], avcc[7]]) as usize, SPS_1080P.len());
        let after_sps = 8 + SPS_1080P.len();
        assert_eq!(avcc[after_sps], 1);
        assert_eq!(&avcc[after_sps + 3..after_sps + 3 + pps.len()], pps);
        // High profile extension: 4:2:0, 8-bit.
        assert_eq!(&avcc[avcc.len() - 4..], &[0xFD, 0xF8, 0xF8, 0]);
    }

    #[test]
    fn rejects_garbage() {
        assert_eq!(parse_sps(&[0x68, 1, 2]), Err(BitstreamError::NotSps));
        assert_eq!(parse_sps(&[0x67, 0x64]), Err(BitstreamError::Truncated));
    }
}
