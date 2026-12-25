//! Sound devices through WASAPI (shared mode). Windows converts between the
//! device's format and ours.

pub(crate) mod capture;
pub(crate) mod output;

use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{E_ACCESSDENIED, ERROR_NOT_FOUND};
use windows::Win32::Media::Audio::{
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
    DEVICE_STATE_ACTIVE, EDataFlow, IAudioClient, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX,
    eCapture, eConsole, eRender,
};
use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PropVariantToStringAlloc};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, STGM_READ,
};
use windows::core::{HSTRING, PWSTR};

use crate::{AudioError, Microphone, SAMPLE_RATE};

/// `WAVE_FORMAT_IEEE_FLOAT`
const FLOAT: u16 = 3;

fn win32(operation: &'static str) -> impl FnOnce(windows::core::Error) -> AudioError {
    move |source| AudioError::Win32 { operation, source }
}

/// COM for the current thread, until dropped.
struct Com(bool);

impl Com {
    fn new() -> Self {
        // SAFETY: balanced by `CoUninitialize` when it succeeded. A thread
        // already set up another way can use the device API as well.
        Self(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: balances the successful `CoInitializeEx` of `new`.
            unsafe { CoUninitialize() };
        }
    }
}

fn enumerator() -> Result<IMMDeviceEnumerator, AudioError> {
    // SAFETY: COM is initialized on this thread (`Com`); a documented class.
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.map_err(win32("MMDeviceEnumerator"))
}

/// Copies and frees a string that COM allocated.
fn take_string(s: PWSTR) -> String {
    if s.is_null() {
        return String::new();
    }
    // SAFETY: a NUL-terminated string returned by the API.
    let text = unsafe { s.to_string() }.unwrap_or_default();
    // SAFETY: allocated with CoTaskMemAlloc, and not used after.
    unsafe { CoTaskMemFree(Some(s.0.cast())) };
    text
}

fn device_id(device: &IMMDevice) -> Result<String, AudioError> {
    // SAFETY: plain getter.
    unsafe { device.GetId() }
        .map(take_string)
        .map_err(win32("IMMDevice::GetId"))
}

fn device_name(device: &IMMDevice) -> Result<String, AudioError> {
    // SAFETY: plain getter.
    let store = unsafe { device.OpenPropertyStore(STGM_READ) }.map_err(win32("OpenPropertyStore"))?;
    // SAFETY: a documented property key.
    let mut value = unsafe { store.GetValue(&PKEY_Device_FriendlyName) }.map_err(win32("IPropertyStore::GetValue"))?;
    // SAFETY: an initialized PROPVARIANT.
    let name = unsafe { PropVariantToStringAlloc(&value) };
    // SAFETY: owned here, and not used after.
    let _ = unsafe { PropVariantClear(&mut value) };
    name.map(take_string).map_err(win32("PropVariantToStringAlloc"))
}

/// The default device of a kind, or `None` when there is none.
fn default_device(enumerator: &IMMDeviceEnumerator, flow: EDataFlow) -> Result<Option<IMMDevice>, AudioError> {
    // SAFETY: plain getter.
    match unsafe { enumerator.GetDefaultAudioEndpoint(flow, eConsole) } {
        Ok(d) => Ok(Some(d)),
        Err(e) if e.code() == ERROR_NOT_FOUND.to_hresult() => Ok(None),
        Err(e) => Err(win32("GetDefaultAudioEndpoint")(e)),
    }
}

fn device_by_id(enumerator: &IMMDeviceEnumerator, id: &str) -> Result<IMMDevice, AudioError> {
    // SAFETY: the string lives across the call.
    unsafe { enumerator.GetDevice(&HSTRING::from(id)) }.map_err(|_| AudioError::NoDevice("such microphone"))
}

/// The microphones plugged in, the default one first.
pub fn microphones() -> Result<Vec<Microphone>, AudioError> {
    let _com = Com::new();
    let enumerator = enumerator()?;
    let default = default_device(&enumerator, eCapture)?
        .map(|d| device_id(&d))
        .transpose()?;
    // SAFETY: plain getter.
    let devices =
        unsafe { enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE) }.map_err(win32("EnumAudioEndpoints"))?;
    // SAFETY: plain getter.
    let count = unsafe { devices.GetCount() }.map_err(win32("IMMDeviceCollection::GetCount"))?;
    let mut list = Vec::new();
    for i in 0..count {
        // SAFETY: `i` is within the collection.
        let device = unsafe { devices.Item(i) }.map_err(win32("IMMDeviceCollection::Item"))?;
        let id = device_id(&device)?;
        list.push(Microphone {
            name: device_name(&device)?,
            default: default.as_ref() == Some(&id),
            id,
        });
    }
    list.sort_by_key(|m| !m.default);
    Ok(list)
}

/// Whether there is something to record the computer's sound from.
pub fn has_output() -> bool {
    let _com = Com::new();
    enumerator()
        .and_then(|e| default_device(&e, eRender))
        .is_ok_and(|d| d.is_some())
}

/// A shared stream of 32-bit float samples at [`SAMPLE_RATE`], not started.
/// `buffer` is in milliseconds.
fn open_client(device: &IMMDevice, channels: u16, flags: u32, buffer: i64) -> Result<IAudioClient, AudioError> {
    // SAFETY: a documented interface of audio endpoints.
    let client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }.map_err(win32("IMMDevice::Activate"))?;
    let frame = channels * 4;
    let format = WAVEFORMATEX {
        wFormatTag: FLOAT,
        nChannels: channels,
        nSamplesPerSec: SAMPLE_RATE,
        nAvgBytesPerSec: SAMPLE_RATE * u32::from(frame),
        nBlockAlign: frame,
        wBitsPerSample: 32,
        cbSize: 0,
    };
    let flags = flags | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
    // SAFETY: a complete format (no extra bytes) that lives across the call.
    unsafe { client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, buffer * 10_000, 0, &format, None) }.map_err(|e| {
        if e.code() == E_ACCESSDENIED {
            AudioError::MicrophoneDenied
        } else {
            win32("IAudioClient::Initialize")(e)
        }
    })?;
    Ok(client)
}
