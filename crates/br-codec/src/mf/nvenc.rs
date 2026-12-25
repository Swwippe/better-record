//! H.264 encoding with NVIDIA's own interface (NVENC), which every NVIDIA
//! driver installs. NVIDIA's Media Foundation encoder does not start on some
//! computers where this one works.
//!
//! The interface is a table of functions that take large C structures, most
//! of them reserved. They are written here as [`Block`]s of the exact size,
//! with the offsets of the fields in use. Sizes, offsets and versions were
//! computed by a C compiler from `nvEncodeAPI.h` 11.1 (MIT licence, drivers
//! 471.41 and later).

use std::ffi::{CStr, c_char, c_void};
use std::sync::Arc;

use br_capture::wgc::D3D11Device;
use br_core::PhysicalSize;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows::core::{GUID, Interface, s, w};

use super::pool::Nv12Pool;
use super::win32;
use crate::{CodecError, EncoderConfig};

pub(crate) const VENDOR: u32 = 0x10DE;

const API: u32 = 0x0100_000B;
const CODEC_H264: GUID = GUID::from_u128(0x6bc82762_4e63_4ca4_aa85_1e50f321f6bf);
const PROFILE_HIGH: GUID = GUID::from_u128(0xe7cbc309_4f7a_4b89_af2a_d537c92be310);
/// The middle one of seven, from fastest to best.
const PRESET_P4: GUID = GUID::from_u128(0x90a7b826_df06_4862_b9d2_cd6d73a08681);
const TUNING_HIGH_QUALITY: u32 = 1;
const CAPS_WIDTH_MAX: u32 = 0x10;
const CAPS_HEIGHT_MAX: u32 = 0x11;
const FORMAT_NV12: u32 = 1;
const PICTURE_FRAME: u32 = 1;
const PICTURE_IDR: u32 = 3;
const FLAG_FORCE_IDR: u32 = 2;
const RATE_VBR: u32 = 1;
const RATE_ADAPTIVE_QUANTIZATION: u32 = 0x8;
const RATE_NO_REORDER_DELAY: u32 = 0x200;
const H264_REPEAT_PARAMETER_SETS: u32 = 0x1000;

/// A structure of the interface, zeroed, in 8-byte words.
#[repr(C, align(8))]
struct Block<const WORDS: usize>([u64; WORDS]);

impl<const WORDS: usize> Block<WORDS> {
    /// Every structure starts with its version.
    fn new(version: u32) -> Self {
        let mut block = Self([0; WORDS]);
        block.set(0, version);
        block
    }

    fn get(&self, offset: usize) -> u32 {
        let shift = (offset % 8) * 8;
        #[expect(clippy::cast_possible_truncation, reason = "the half asked for")]
        let half = (self.0[offset / 8] >> shift) as u32;
        half
    }

    fn set(&mut self, offset: usize, value: u32) {
        let shift = (offset % 8) * 8;
        let word = &mut self.0[offset / 8];
        *word = (*word & !(0xFFFF_FFFF << shift)) | (u64::from(value) << shift);
    }

    fn set_u64(&mut self, offset: usize, value: u64) {
        debug_assert_eq!(offset % 8, 0);
        self.0[offset / 8] = value;
    }

    fn pointer(&self, offset: usize) -> *mut c_void {
        debug_assert_eq!(offset % 8, 0);
        std::ptr::with_exposed_provenance_mut(usize::try_from(self.0[offset / 8]).unwrap_or(0))
    }

    fn set_pointer(&mut self, offset: usize, value: *mut c_void) {
        self.set_u64(offset, value.expose_provenance() as u64);
    }

    fn set_guid(&mut self, offset: usize, value: GUID) {
        self.set(offset, value.data1);
        self.set(offset + 4, u32::from(value.data2) | (u32::from(value.data3) << 16));
        let [a, b, c, d, e, f, g, h] = value.data4;
        self.set(offset + 8, u32::from_le_bytes([a, b, c, d]));
        self.set(offset + 12, u32::from_le_bytes([e, f, g, h]));
    }

    fn as_mut_ptr(&mut self) -> *mut c_void {
        std::ptr::from_mut(self).cast()
    }
}

/// `NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS`.
mod open {
    pub(super) const VERSION: u32 = 0x7101_000B;
    pub(super) const WORDS: usize = 1552 / 8;
    pub(super) const DEVICE: usize = 8;
    pub(super) const API_VERSION: usize = 24;
}

/// `NV_ENC_PRESET_CONFIG`, whose `NV_ENC_CONFIG` starts at `CONFIG`.
mod preset {
    pub(super) const VERSION: u32 = 0xF104_000B;
    pub(super) const WORDS: usize = 5128 / 8;
    pub(super) const CONFIG: usize = 8;
}

/// `NV_ENC_CONFIG`, with its rate control and H.264 parts.
mod config {
    pub(super) const VERSION: u32 = 0xF107_000B;
    pub(super) const PROFILE: usize = 4;
    pub(super) const GOP_LENGTH: usize = 20;
    pub(super) const FRAME_INTERVAL_P: usize = 24;
    const RATE: usize = 40;
    pub(super) const RATE_MODE: usize = RATE + 4;
    pub(super) const RATE_AVERAGE: usize = RATE + 20;
    pub(super) const RATE_MAX: usize = RATE + 24;
    pub(super) const RATE_BUFFER: usize = RATE + 28;
    pub(super) const RATE_BUFFER_START: usize = RATE + 32;
    pub(super) const RATE_FLAGS: usize = RATE + 36;
    /// One byte, then its fraction, then two bytes of the lookahead depth.
    pub(super) const RATE_QUALITY: usize = RATE + 88;
    pub(super) const RATE_PASSES: usize = RATE + 100;
    const H264: usize = 168;
    pub(super) const H264_FLAGS: usize = H264;
    pub(super) const H264_IDR_PERIOD: usize = H264 + 8;
    const VUI: usize = H264 + 72;
    pub(super) const VUI_SIGNAL_PRESENT: usize = VUI + 8;
    pub(super) const VUI_FORMAT: usize = VUI + 12;
    pub(super) const VUI_FULL_RANGE: usize = VUI + 16;
    pub(super) const VUI_COLOUR_PRESENT: usize = VUI + 20;
    pub(super) const VUI_PRIMARIES: usize = VUI + 24;
    pub(super) const VUI_TRANSFER: usize = VUI + 28;
    pub(super) const VUI_MATRIX: usize = VUI + 32;
    pub(super) const VUI_RESTRICTIONS: usize = VUI + 48;
}

/// `NV_ENC_INITIALIZE_PARAMS`.
mod initialize {
    pub(super) const VERSION: u32 = 0xF105_000B;
    pub(super) const WORDS: usize = 1808 / 8;
    pub(super) const CODEC: usize = 4;
    pub(super) const PRESET: usize = 20;
    pub(super) const WIDTH: usize = 36;
    pub(super) const HEIGHT: usize = 40;
    pub(super) const ASPECT_WIDTH: usize = 44;
    pub(super) const ASPECT_HEIGHT: usize = 48;
    pub(super) const RATE_NUMERATOR: usize = 52;
    pub(super) const RATE_DENOMINATOR: usize = 56;
    pub(super) const CHOOSE_PICTURE_TYPES: usize = 64;
    pub(super) const CONFIG: usize = 88;
    pub(super) const TUNING: usize = 136;
}

/// `NV_ENC_CAPS_PARAM`.
mod caps {
    pub(super) const VERSION: u32 = 0x7101_000B;
    pub(super) const WORDS: usize = 256 / 8;
    pub(super) const QUERY: usize = 4;
}

/// `NV_ENC_CREATE_BITSTREAM_BUFFER`.
mod bitstream {
    pub(super) const VERSION: u32 = 0x7101_000B;
    pub(super) const WORDS: usize = 776 / 8;
    pub(super) const BUFFER: usize = 16;
}

/// `NV_ENC_REGISTER_RESOURCE`.
mod register {
    pub(super) const VERSION: u32 = 0x7103_000B;
    pub(super) const WORDS: usize = 1536 / 8;
    pub(super) const WIDTH: usize = 8;
    pub(super) const HEIGHT: usize = 12;
    pub(super) const RESOURCE: usize = 24;
    pub(super) const REGISTERED: usize = 32;
    pub(super) const FORMAT: usize = 40;
}

/// `NV_ENC_MAP_INPUT_RESOURCE`.
mod map {
    pub(super) const VERSION: u32 = 0x7104_000B;
    pub(super) const WORDS: usize = 1544 / 8;
    pub(super) const REGISTERED: usize = 16;
    pub(super) const MAPPED: usize = 24;
    pub(super) const FORMAT: usize = 32;
}

/// `NV_ENC_PIC_PARAMS`.
mod picture {
    pub(super) const VERSION: u32 = 0xF104_000B;
    pub(super) const WORDS: usize = 3344 / 8;
    pub(super) const WIDTH: usize = 4;
    pub(super) const HEIGHT: usize = 8;
    pub(super) const PITCH: usize = 12;
    pub(super) const FLAGS: usize = 16;
    pub(super) const TIME: usize = 24;
    pub(super) const DURATION: usize = 32;
    pub(super) const INPUT: usize = 40;
    pub(super) const OUTPUT: usize = 48;
    pub(super) const FORMAT: usize = 64;
    pub(super) const STRUCTURE: usize = 68;
}

/// `NV_ENC_LOCK_BITSTREAM`.
mod lock {
    pub(super) const VERSION: u32 = 0x7101_000B;
    pub(super) const WORDS: usize = 1544 / 8;
    pub(super) const OUTPUT: usize = 8;
    pub(super) const SIZE: usize = 36;
    pub(super) const DATA: usize = 56;
    pub(super) const PICTURE_TYPE: usize = 64;
}

type Session = *mut c_void;
/// The functions that take the session and one structure or handle.
type Call = unsafe extern "system" fn(Session, *mut c_void) -> u32;

type Create = unsafe extern "system" fn(*mut c_void) -> u32;
type Capability = unsafe extern "system" fn(Session, GUID, *mut c_void, *mut i32) -> u32;
type Preset = unsafe extern "system" fn(Session, GUID, GUID, u32, *mut c_void) -> u32;
type Open = unsafe extern "system" fn(*mut c_void, *mut Session) -> u32;
type LastError = unsafe extern "system" fn(Session) -> *const c_char;
type Destroy = unsafe extern "system" fn(Session) -> u32;

/// The functions in use, from `NV_ENCODE_API_FUNCTION_LIST`.
struct Functions {
    capability: Capability,
    preset: Preset,
    open: Open,
    last_error: LastError,
    destroy: Destroy,
    initialize: Call,
    create_bitstream: Call,
    destroy_bitstream: Call,
    encode: Call,
    lock: Call,
    unlock: Call,
    map: Call,
    unmap: Call,
    register: Call,
    unregister: Call,
}

impl Functions {
    fn load() -> Result<Self, CodecError> {
        const VERSION: u32 = 0x7102_000B;
        // SAFETY: a library of the driver, from the system folder only. It
        // stays loaded: the table below points into it.
        let library = unsafe { LoadLibraryExW(w!("nvEncodeAPI64.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }
            .map_err(win32("LoadLibraryExW(nvEncodeAPI64)"))?;
        // SAFETY: a loaded library and a NUL-terminated name.
        let create = unsafe { GetProcAddress(library, s!("NvEncodeAPICreateInstance")) }.ok_or(
            CodecError::Unsupported("nvEncodeAPI64.dll without NvEncodeAPICreateInstance"),
        )?;
        // SAFETY: the documented signature of this function.
        let create = unsafe { std::mem::transmute::<unsafe extern "system" fn() -> isize, Create>(create) };
        let mut list = Block::<{ 2552 / 8 }>::new(VERSION);
        // SAFETY: a table of the size and version announced.
        check("NvEncodeAPICreateInstance", unsafe { create(list.as_mut_ptr()) })?;
        let all = [64, 96, 120, 128, 136, 144, 152, 208, 216, 224, 240, 248, 256, 304, 320];
        if all.iter().any(|&offset| list.pointer(offset).is_null()) {
            return Err(CodecError::Unsupported("the NVIDIA driver lacks encoding functions"));
        }
        // SAFETY: not null (checked above), with the documented signature.
        let call = |offset: usize| unsafe { std::mem::transmute::<*mut c_void, Call>(list.pointer(offset)) };
        Ok(Self {
            // SAFETY: as above.
            capability: unsafe { std::mem::transmute::<*mut c_void, Capability>(list.pointer(64)) },
            initialize: call(96),
            create_bitstream: call(120),
            destroy_bitstream: call(128),
            encode: call(136),
            lock: call(144),
            unlock: call(152),
            map: call(208),
            unmap: call(216),
            // SAFETY: as above.
            destroy: unsafe { std::mem::transmute::<*mut c_void, Destroy>(list.pointer(224)) },
            // SAFETY: as above.
            open: unsafe { std::mem::transmute::<*mut c_void, Open>(list.pointer(240)) },
            register: call(248),
            unregister: call(256),
            // SAFETY: as above.
            last_error: unsafe { std::mem::transmute::<*mut c_void, LastError>(list.pointer(304)) },
            // SAFETY: as above.
            preset: unsafe { std::mem::transmute::<*mut c_void, Preset>(list.pointer(320)) },
        })
    }
}

fn check(operation: &'static str, status: u32) -> Result<(), CodecError> {
    if status == 0 {
        Ok(())
    } else {
        Err(CodecError::Nvenc {
            operation,
            status,
            detail: String::new(),
        })
    }
}

pub(crate) struct Encoded {
    /// Annex B, with SPS and PPS on keyframes.
    pub(crate) data: Vec<u8>,
    pub(crate) keyframe: bool,
}

/// An encoding session on the pool's surfaces. Used by one thread.
pub(crate) struct Nvenc {
    functions: Functions,
    session: Session,
    /// The pool's surfaces as the encoder knows them, in the same order.
    registered: Vec<*mut c_void>,
    output: *mut c_void,
    size: PhysicalSize,
    pool: Arc<Nv12Pool>,
    _device: Arc<D3D11Device>,
}

impl Nvenc {
    pub(crate) fn open(
        device: Arc<D3D11Device>,
        pool: Arc<Nv12Pool>,
        config: &EncoderConfig,
    ) -> Result<Self, CodecError> {
        let functions = Functions::load()?;
        let mut params = Block::<{ open::WORDS }>::new(open::VERSION);
        params.set_pointer(open::DEVICE, device.device().as_raw());
        params.set(open::API_VERSION, API);
        let mut session: Session = std::ptr::null_mut();
        // SAFETY: a structure of the size and version announced, a live D3D11
        // device (kept by the value returned) and a valid out-pointer.
        let status = unsafe { (functions.open)(params.as_mut_ptr(), &raw mut session) };
        // From here on, dropping the value closes the session, which the
        // interface asks for even when opening it failed.
        let mut encoder = Self {
            functions,
            session,
            registered: Vec::new(),
            output: std::ptr::null_mut(),
            size: pool.size(),
            pool,
            _device: device,
        };
        check("NvEncOpenEncodeSessionEx", status)?;
        encoder.initialize(config)?;
        encoder.create_buffers()?;
        Ok(encoder)
    }

    fn initialize(&mut self, wanted: &EncoderConfig) -> Result<(), CodecError> {
        let (width, height) = (self.size.width, self.size.height);
        if width > self.capability(CAPS_WIDTH_MAX)? || height > self.capability(CAPS_HEIGHT_MAX)? {
            return Err(CodecError::Unsupported("picture too large for this NVIDIA card"));
        }
        let mut preset = Block::<{ preset::WORDS }>::new(preset::VERSION);
        preset.set(preset::CONFIG, config::VERSION);
        // SAFETY: an open session and a structure of the version announced.
        let status = unsafe {
            (self.functions.preset)(
                self.session,
                CODEC_H264,
                PRESET_P4,
                TUNING_HIGH_QUALITY,
                preset.as_mut_ptr(),
            )
        };
        self.check("NvEncGetEncodePresetConfigEx", status)?;

        // The preset's settings, with ours on top.
        let mut set = |offset: usize, value: u32| preset.set(preset::CONFIG + offset, value);
        let gop = wanted.gop_frames();
        set(config::GOP_LENGTH, gop);
        // No B-frames.
        set(config::FRAME_INTERVAL_P, 1);
        set(config::RATE_MODE, RATE_VBR);
        // No average: the quality decides, up to the maximum.
        set(config::RATE_AVERAGE, 0);
        set(config::RATE_MAX, wanted.effective_bitrate().saturating_mul(3));
        set(config::RATE_BUFFER, 0);
        set(config::RATE_BUFFER_START, 0);
        set(config::RATE_FLAGS, RATE_ADAPTIVE_QUANTIZATION | RATE_NO_REORDER_DELAY);
        set(config::RATE_QUALITY, quantizer(wanted.quality));
        set(config::RATE_PASSES, 0);
        set(config::H264_IDR_PERIOD, gop);
        // BT.709 limited range, as the converter makes it.
        set(config::VUI_SIGNAL_PRESENT, 1);
        set(config::VUI_FORMAT, 5);
        set(config::VUI_FULL_RANGE, 0);
        set(config::VUI_COLOUR_PRESENT, 1);
        set(config::VUI_PRIMARIES, 1);
        set(config::VUI_TRANSFER, 1);
        set(config::VUI_MATRIX, 1);
        set(config::VUI_RESTRICTIONS, 1);
        let flags = preset::CONFIG + config::H264_FLAGS;
        preset.set(flags, preset.get(flags) | H264_REPEAT_PARAMETER_SETS);
        preset.set_guid(preset::CONFIG + config::PROFILE, PROFILE_HIGH);

        let mut params = Block::<{ initialize::WORDS }>::new(initialize::VERSION);
        params.set_guid(initialize::CODEC, CODEC_H264);
        params.set_guid(initialize::PRESET, PRESET_P4);
        params.set(initialize::WIDTH, width);
        params.set(initialize::HEIGHT, height);
        params.set(initialize::ASPECT_WIDTH, width);
        params.set(initialize::ASPECT_HEIGHT, height);
        params.set(initialize::RATE_NUMERATOR, wanted.fps.max(1));
        params.set(initialize::RATE_DENOMINATOR, 1);
        params.set(initialize::CHOOSE_PICTURE_TYPES, 1);
        params.set(initialize::TUNING, TUNING_HIGH_QUALITY);
        let settings = preset.as_mut_ptr().wrapping_byte_add(preset::CONFIG);
        params.set_pointer(initialize::CONFIG, settings);
        // SAFETY: an open session; both structures live through the call.
        let status = unsafe { (self.functions.initialize)(self.session, params.as_mut_ptr()) };
        self.check("NvEncInitializeEncoder", status)
    }

    fn create_buffers(&mut self) -> Result<(), CodecError> {
        let mut params = Block::<{ bitstream::WORDS }>::new(bitstream::VERSION);
        // SAFETY: an initialized session and a structure of the version announced.
        let status = unsafe { (self.functions.create_bitstream)(self.session, params.as_mut_ptr()) };
        self.check("NvEncCreateBitstreamBuffer", status)?;
        self.output = params.pointer(bitstream::BUFFER);

        for slot in 0..self.pool.len() {
            let mut params = Block::<{ register::WORDS }>::new(register::VERSION);
            params.set(register::WIDTH, self.size.width);
            params.set(register::HEIGHT, self.size.height);
            params.set_pointer(register::RESOURCE, self.pool.surface(slot).as_raw());
            params.set(register::FORMAT, FORMAT_NV12);
            // SAFETY: a live texture of the session's device, kept by the pool.
            let status = unsafe { (self.functions.register)(self.session, params.as_mut_ptr()) };
            self.check("NvEncRegisterResource", status)?;
            self.registered.push(params.pointer(register::REGISTERED));
        }
        Ok(())
    }

    /// Encodes the surface `slot` and waits for the result: without B-frames
    /// or lookahead, every picture gives one. The surface is free afterwards.
    pub(crate) fn encode(
        &mut self,
        slot: usize,
        time: i64,
        duration: i64,
        keyframe: bool,
    ) -> Result<Encoded, CodecError> {
        let registered = *self
            .registered
            .get(slot)
            .ok_or(CodecError::Unsupported("unknown NV12 surface"))?;
        let mut mapping = Block::<{ map::WORDS }>::new(map::VERSION);
        mapping.set_pointer(map::REGISTERED, registered);
        // SAFETY: an initialized session and a surface registered with it.
        let status = unsafe { (self.functions.map)(self.session, mapping.as_mut_ptr()) };
        self.check("NvEncMapInputResource", status)?;
        let mapped = mapping.pointer(map::MAPPED);
        let result = self.encode_mapped(mapped, mapping.get(map::FORMAT), time, duration, keyframe);
        // SAFETY: mapped above; its picture is encoded, or was refused.
        let status = unsafe { (self.functions.unmap)(self.session, mapped) };
        let encoded = result?;
        self.check("NvEncUnmapInputResource", status)?;
        Ok(encoded)
    }

    fn encode_mapped(
        &mut self,
        mapped: *mut c_void,
        format: u32,
        time: i64,
        duration: i64,
        keyframe: bool,
    ) -> Result<Encoded, CodecError> {
        let mut params = Block::<{ picture::WORDS }>::new(picture::VERSION);
        params.set(picture::WIDTH, self.size.width);
        params.set(picture::HEIGHT, self.size.height);
        params.set(picture::PITCH, self.size.width);
        params.set(picture::FLAGS, if keyframe { FLAG_FORCE_IDR } else { 0 });
        params.set_u64(picture::TIME, time.cast_unsigned());
        params.set_u64(picture::DURATION, duration.cast_unsigned());
        params.set_pointer(picture::INPUT, mapped);
        params.set_pointer(picture::OUTPUT, self.output);
        params.set(picture::FORMAT, format);
        params.set(picture::STRUCTURE, PICTURE_FRAME);
        // SAFETY: an initialized session, a mapped surface and its own buffer.
        let status = unsafe { (self.functions.encode)(self.session, params.as_mut_ptr()) };
        self.check("NvEncEncodePicture", status)?;

        let mut locked = Block::<{ lock::WORDS }>::new(lock::VERSION);
        locked.set_pointer(lock::OUTPUT, self.output);
        // SAFETY: the buffer the picture above is written to; waits for it.
        let status = unsafe { (self.functions.lock)(self.session, locked.as_mut_ptr()) };
        self.check("NvEncLockBitstream", status)?;
        let (data, len) = (locked.pointer(lock::DATA), locked.get(lock::SIZE) as usize);
        let data = if data.is_null() {
            Vec::new()
        } else {
            // SAFETY: the driver holds `len` bytes there until the unlock below.
            unsafe { std::slice::from_raw_parts(data.cast::<u8>(), len) }.to_vec()
        };
        // SAFETY: locked above.
        let status = unsafe { (self.functions.unlock)(self.session, self.output) };
        self.check("NvEncUnlockBitstream", status)?;
        if data.is_empty() {
            return Err(CodecError::Unsupported("the NVIDIA encoder gave an empty picture"));
        }
        Ok(Encoded {
            data,
            keyframe: locked.get(lock::PICTURE_TYPE) == PICTURE_IDR,
        })
    }

    fn capability(&self, which: u32) -> Result<u32, CodecError> {
        let mut params = Block::<{ caps::WORDS }>::new(caps::VERSION);
        params.set(caps::QUERY, which);
        let mut value = 0i32;
        // SAFETY: an open session, a structure of the version announced and a
        // valid out-pointer.
        let status =
            unsafe { (self.functions.capability)(self.session, CODEC_H264, params.as_mut_ptr(), &raw mut value) };
        self.check("NvEncGetEncodeCaps", status)?;
        Ok(u32::try_from(value).unwrap_or(0))
    }

    /// Adds what the driver says about a failure.
    fn check(&self, operation: &'static str, status: u32) -> Result<(), CodecError> {
        if status == 0 {
            return Ok(());
        }
        // SAFETY: an open session; the text belongs to it.
        let text = unsafe { (self.functions.last_error)(self.session) };
        let detail = if text.is_null() {
            String::new()
        } else {
            // SAFETY: a NUL-terminated text, copied before any other call.
            unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned()
        };
        Err(CodecError::Nvenc {
            operation,
            status,
            detail,
        })
    }
}

impl Drop for Nvenc {
    fn drop(&mut self) {
        if self.session.is_null() {
            return;
        }
        for &surface in &self.registered {
            // SAFETY: registered by this session, unmapped after each picture.
            unsafe { (self.functions.unregister)(self.session, surface) };
        }
        if !self.output.is_null() {
            // SAFETY: made by this session, and not locked.
            unsafe { (self.functions.destroy_bitstream)(self.session, self.output) };
        }
        // SAFETY: closed once; nothing uses it afterwards.
        unsafe { (self.functions.destroy)(self.session) };
    }
}

/// Our quality (1 to 100) as an H.264 quantizer: 100 gives 13, the default of
/// 70 gives 23, and lower is better.
fn quantizer(quality: u8) -> u32 {
    46 - u32::from(quality.clamp(1, 100)) / 3
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_are_written_where_they_belong() {
        let mut block = Block::<4>::new(0x1122_3344);
        block.set(4, 0x5566_7788);
        block.set(4, 0x99AA_BBCC);
        block.set_guid(12, CODEC_H264);
        assert_eq!(
            (block.get(0), block.get(4), block.get(8)),
            (0x1122_3344, 0x99AA_BBCC, 0)
        );
        assert_eq!(block.0[0], 0x99AA_BBCC_1122_3344);
        assert_eq!(block.get(12), 0x6bc8_2762);
        assert_eq!(block.get(16), 0x4ca4_4e63);
        assert_eq!(block.get(20), 0x501e_85aa);
        assert_eq!(block.get(24), 0xbff6_21f3);
        assert_eq!(block.get(28), 0);
    }

    #[test]
    fn a_better_quality_is_a_lower_quantizer() {
        assert_eq!((quantizer(100), quantizer(70), quantizer(0)), (13, 23, 46));
    }
}
