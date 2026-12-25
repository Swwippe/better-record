# ADR 0018: webcam

Status: accepted

## Recording

- The webcam is a separate track, `webcam.mp4`, next to `screen.mp4`. Nothing about its place in the video is recorded: the corner, the size and the layouts are edits.
- It is read with Media Foundation's source reader, at the best format up to 1080p and about 30 pictures a second.
- Virtual cameras (OBS, NVIDIA Broadcast) register with DirectShow only, which Media Foundation does not list. They are read through a DirectShow graph with a sample grabber, and their NV12, YUY2 or RGB pictures are converted on the CPU. Real devices always go through Media Foundation.
- It has its own thread, D3D11 device and encoder. A slow webcam cannot delay the screen, and a webcam that is unplugged ends its own track only: what it filmed is kept and the page says that it stopped.
- Its pictures carry the device's times on the clock that the screen uses. It is turned on before the recording's origin, so that it has adapted to the light, and pictures from before the origin are dropped.
- Recovery after a crash repairs `webcam.mp4` like `screen.mp4`. A webcam file that cannot be repaired is left out and the recording still opens.

## Showing it

- By default it is in a corner. Blocks on the timeline put it full screen, beside the screen or hide it for a while, in recording time like zooms, so that cuts and speed changes apply to it.
- Between two layouts the picture moves and is blurred by its own movement, in the shader that already does this for the screen.
- The preview and the export use the same code.

## Not done

Removing what is behind the person needs a segmentation model. None is included, and the app does not offer it.
