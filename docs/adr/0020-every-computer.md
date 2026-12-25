# ADR 0020: Every graphics card, weak computers, live source pictures

## Choosing what encodes

In this order, for any brand:

1. The encoder of the graphics card that drives the display: the pictures are
   already there.
2. The encoder of another graphics card of the computer. Windows then copies
   the pictures from one card to the other.
3. Windows' own encoder, on the processor.

On an NVIDIA card, step 1 uses NVIDIA's own interface, NVENC (`mf/nvenc.rs`),
and falls back to Media Foundation. On the test laptop (Intel Iris Xe and RTX
4070), NVIDIA's Media Foundation encoder cannot be started (`E_UNEXPECTED`, in
ffmpeg's `h264_mf` too), so a display plugged into the NVIDIA card used to be
encoded on the processor.

- `nvEncodeAPI64.dll` comes with the driver and is loaded from the system
  folder only. The interface version is 11.1: drivers 471.41 (2021) and later.
- The structures are plain blocks of words. Their field positions were computed
  by a C compiler from NVIDIA's header (MIT licence), which is not included.
- A sleeping card dropped 5 to 16 pictures at the start of a 4K recording.
  Opening the encoder now encodes throwaway pictures for up to 400 ms, which
  wakes it up and proves that it works before it is chosen.

Any other hardware encoder (AMD, Intel, Qualcomm) goes through Media
Foundation, and must prove itself too: the first time it is chosen for a size,
it encodes 4 pictures and drains, within 3 seconds. Some drivers accept every
setting and then fail, or never answer, once pictures come; the next encoder is
then tried before the recording starts. This takes 0.3 s with Intel Quick Sync,
once while the app runs.

## What encoding costs

`what_encoding_costs` (br-codec, release, i7 with Iris Xe and RTX 4070), pictures changing
everywhere, no picture dropped:

| Encoder | Picture | One core |
|---|---|---|
| Intel Quick Sync | 1920 x 1080, 60 per second | 8 % |
| Intel Quick Sync | 3840 x 2160, 60 per second | 11 % |
| NVIDIA NVENC | 1920 x 1080, 60 per second | 2 to 4 % |
| NVIDIA NVENC | 3840 x 2160, 60 per second | 0 to 3 % |
| Windows, on the processor | 1920 x 1080, 60 per second | 56 % |
| Windows, on the processor | 1920 x 1080, 30 per second | 37 % |
| Windows, on the processor | 2560 x 1440, 60 per second | 117 % |

With a graphics card there is nothing to trade. Without one, a small processor
cannot follow a large picture at 60: above 16 million pixels per second for
each logical processor, 30 images per second are recorded instead. The size
and the quality setting stay the same.

## Very large displays

H.264 encoders take 4096 pixels at most on a side. A larger display (5K, 8K,
5120 x 1440) used to be refused by all of them, so nothing could be recorded.
It is now scaled down by the GPU to the largest size of the same shape that
fits. `nv12::Placement` carries the scale, so the cursor, the zooms and the
clicks stay in place. Everything up to 4096 x 2304 keeps its exact pixels.

## Pictures of the sources

The New recording page shows what each display and window shows now. They are
taken with GDI (`br-platform`, `preview.rs`) rather than with the capture API:
no session, no yellow border, nothing kept in memory between two pictures, 15
to 20 ms for a small window and 140 ms for a display.

- Only the selected source and its two neighbours on each side are pictured.
  The selected window is refreshed every 3 seconds while the app has the focus.
- When the app leaves the screen during recordings, it also leaves the picture
  of the display, through `WDA_EXCLUDEFROMCAPTURE`, for the time of that
  picture. That is why a display is only pictured again when the list is.
- A window that does not answer is not asked: `PrintWindow` would wait for it.
- The pictures stay in memory and are never written to the disk.

## Not verified

No AMD card was available: AMD goes through the same Media Foundation path as
Intel, with the same trial and fallbacks, but no recording has been made on one.

NVENC was tried on one card and one driver (RTX 4070 Laptop, 621.24).
