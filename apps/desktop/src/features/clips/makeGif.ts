import { applyPalette, GIFEncoder, quantize } from "gifenc";

const FPS = 12;

function seek(video: HTMLVideoElement, time: number) {
  return new Promise<void>((done, failed) => {
    video.onseeked = () => {
      done();
    };
    video.onerror = () => {
      failed(new Error("the clip cannot be read"));
    };
    video.currentTime = time;
  });
}

/** A GIF of `seconds` of the clip at `url`, from `start`. */
export async function makeGif(
  url: string,
  start: number,
  seconds: number,
  width: number,
  progress: (done: number) => void,
): Promise<Uint8Array> {
  const video = document.createElement("video");
  // Without this the pictures of the clip cannot be read back.
  video.crossOrigin = "anonymous";
  video.muted = true;
  video.preload = "auto";
  await new Promise<void>((done, failed) => {
    video.onloadeddata = () => {
      done();
    };
    video.onerror = () => {
      failed(new Error("the clip cannot be read"));
    };
    video.src = url;
  });
  const canvas = document.createElement("canvas");
  canvas.width = width;
  canvas.height = Math.max(1, Math.round((width * video.videoHeight) / Math.max(1, video.videoWidth)));
  const pen = canvas.getContext("2d", { willReadFrequently: true });
  if (!pen) throw new Error("no canvas to draw on");
  const gif = GIFEncoder();
  const length = Math.max(0, Math.min(seconds, video.duration - start));
  const frames = Math.max(1, Math.floor(length * FPS));
  for (let n = 0; n < frames; n++) {
    await seek(video, start + n / FPS);
    pen.drawImage(video, 0, 0, canvas.width, canvas.height);
    const { data } = pen.getImageData(0, 0, canvas.width, canvas.height);
    const palette = quantize(data, 256);
    gif.writeFrame(applyPalette(data, palette), canvas.width, canvas.height, { palette, delay: 1000 / FPS });
    progress((n + 1) / frames);
  }
  gif.finish();
  return gif.bytes();
}
