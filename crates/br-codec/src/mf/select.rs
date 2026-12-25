//! Finding an H.264 encoder MFT.

use windows::Win32::Media::MediaFoundation::{
    IMFActivate, IMFAttributes, MFCreateAttributes, MFMediaType_Video, MFT_CATEGORY_VIDEO_ENCODER,
    MFT_ENUM_ADAPTER_LUID, MFT_ENUM_FLAG, MFT_ENUM_FLAG_HARDWARE, MFT_ENUM_FLAG_LOCALMFT, MFT_ENUM_FLAG_SORTANDFILTER,
    MFT_ENUM_FLAG_SYNCMFT, MFT_ENUM_HARDWARE_VENDOR_ID_Attribute, MFT_FRIENDLY_NAME_Attribute, MFT_REGISTER_TYPE_INFO,
    MFTEnum2, MFTEnumEx, MFVideoFormat_H264, MFVideoFormat_NV12,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::core::PWSTR;

use super::win32;
use crate::CodecError;

#[derive(Clone)]
pub(crate) struct Candidate {
    pub(crate) activate: IMFActivate,
    pub(crate) name: String,
    /// The adapter it was listed for (see [`hardware_for_adapter`]).
    pub(crate) luid: Option<u64>,
    /// PCI vendor of a hardware MFT, from `VEN_xxxx`.
    pub(crate) vendor_id: Option<u32>,
}

/// Hardware H.264 encoders accepting NV12, as listed for the adapter `luid`,
/// best first. On a hybrid laptop `MFTEnum2` still lists the other vendor's
/// encoder: only `MFT_MESSAGE_SET_D3D_MANAGER` accepting the capture device
/// proves an encoder runs on it.
pub(crate) fn hardware_for_adapter(luid: u64) -> Result<Vec<Candidate>, CodecError> {
    let mut attributes: Option<IMFAttributes> = None;
    // SAFETY: valid out-pointer.
    unsafe { MFCreateAttributes(&mut attributes, 1) }.map_err(win32("MFCreateAttributes"))?;
    let attributes = attributes.ok_or(CodecError::Unsupported("MFCreateAttributes returned nothing"))?;
    // SAFETY: plain attribute setter.
    unsafe { attributes.SetUINT64(&MFT_ENUM_ADAPTER_LUID, luid) }.map_err(win32("MFT_ENUM_ADAPTER_LUID"))?;
    let flags = MFT_ENUM_FLAG(MFT_ENUM_FLAG_HARDWARE.0 | MFT_ENUM_FLAG_SORTANDFILTER.0);
    collect(|array, count| {
        let (input, output) = type_infos();
        // SAFETY: valid out-pointers; the attribute store lives across the call.
        unsafe {
            MFTEnum2(
                MFT_CATEGORY_VIDEO_ENCODER,
                flags,
                Some(&input),
                Some(&output),
                &attributes,
                array,
                count,
            )
        }
        .map_err(win32("MFTEnum2"))
    })
    .map(|list| list.into_iter().map(|c| Candidate { luid: Some(luid), ..c }).collect())
}

/// Software H.264 encoders accepting NV12, best first.
pub(crate) fn software() -> Result<Vec<Candidate>, CodecError> {
    let flags = MFT_ENUM_FLAG(MFT_ENUM_FLAG_SYNCMFT.0 | MFT_ENUM_FLAG_LOCALMFT.0 | MFT_ENUM_FLAG_SORTANDFILTER.0);
    collect(|array, count| {
        let (input, output) = type_infos();
        // SAFETY: valid out-pointers.
        unsafe {
            MFTEnumEx(
                MFT_CATEGORY_VIDEO_ENCODER,
                flags,
                Some(&input),
                Some(&output),
                array,
                count,
            )
        }
        .map_err(win32("MFTEnumEx"))
    })
}

fn type_infos() -> (MFT_REGISTER_TYPE_INFO, MFT_REGISTER_TYPE_INFO) {
    (
        MFT_REGISTER_TYPE_INFO {
            guidMajorType: MFMediaType_Video,
            guidSubtype: MFVideoFormat_NV12,
        },
        MFT_REGISTER_TYPE_INFO {
            guidMajorType: MFMediaType_Video,
            guidSubtype: MFVideoFormat_H264,
        },
    )
}

/// Runs an enumeration that returns a `CoTaskMemAlloc` array of activation
/// objects, and takes ownership of each.
fn collect(
    enumerate: impl FnOnce(*mut *mut Option<IMFActivate>, *mut u32) -> Result<(), CodecError>,
) -> Result<Vec<Candidate>, CodecError> {
    let mut array: *mut Option<IMFActivate> = std::ptr::null_mut();
    let mut count = 0u32;
    enumerate(&mut array, &mut count)?;
    if array.is_null() {
        return Ok(Vec::new());
    }
    // SAFETY: the enumeration returned `count` initialized entries at `array`.
    let entries = unsafe { std::slice::from_raw_parts_mut(array, count as usize) };
    // Take ownership of each reference so it is released exactly once.
    let activates: Vec<IMFActivate> = entries.iter_mut().filter_map(Option::take).collect();
    // SAFETY: the array itself was allocated with CoTaskMemAlloc.
    unsafe { CoTaskMemFree(Some(array.cast())) };
    Ok(activates
        .into_iter()
        .map(|activate| Candidate {
            name: friendly_name(&activate),
            luid: None,
            vendor_id: vendor_id(&activate),
            activate,
        })
        .collect())
}

/// `MFT_ENUM_HARDWARE_VENDOR_ID_Attribute` is a string such as `VEN_8086`.
fn vendor_id(activate: &IMFActivate) -> Option<u32> {
    let text = allocated_string(activate, &MFT_ENUM_HARDWARE_VENDOR_ID_Attribute)?;
    u32::from_str_radix(text.trim().strip_prefix("VEN_")?, 16).ok()
}

fn friendly_name(activate: &IMFActivate) -> String {
    allocated_string(activate, &MFT_FRIENDLY_NAME_Attribute).unwrap_or_else(|| "unnamed encoder".to_owned())
}

fn allocated_string(activate: &IMFActivate, key: &windows::core::GUID) -> Option<String> {
    let mut text = PWSTR::null();
    let mut len = 0u32;
    // SAFETY: on success the string is allocated by MF and freed below.
    unsafe { activate.GetAllocatedString(key, &mut text, &mut len) }.ok()?;
    // SAFETY: `text` points to `len` UTF-16 units.
    let value = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text.0, len as usize) });
    // SAFETY: allocated by GetAllocatedString.
    unsafe { CoTaskMemFree(Some(text.0.cast())) };
    Some(value)
}

/// The LUID as `high:low`, the format used everywhere else.
pub(crate) fn format_luid(luid: u64) -> String {
    format!("{:08x}:{:08x}", luid >> 32, luid & 0xFFFF_FFFF)
}
