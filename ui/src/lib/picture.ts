// A chosen picture made small: a square from its middle, as a `data:` URL the core keeps (specs/025 in mixtape).

const SIDE = 256;

/** The largest square in the middle of a picture. */
export function middle(width: number, height: number) {
  const side = Math.min(width, height);
  return { x: Math.floor((width - side) / 2), y: Math.floor((height - side) / 2), side };
}

/** Rejects what the browser cannot read as a picture. */
export async function squarePicture(file: Blob): Promise<string> {
  const image = await createImageBitmap(file);
  try {
    const { x, y, side } = middle(image.width, image.height);
    const canvas = document.createElement("canvas");
    canvas.width = canvas.height = SIDE;
    const pen = canvas.getContext("2d");
    if (!pen || side === 0) throw new Error("no picture");
    pen.imageSmoothingQuality = "high";
    pen.drawImage(image, x, y, side, side, 0, 0, SIDE, SIDE);
    return canvas.toDataURL("image/jpeg", 0.86);
  } finally {
    image.close();
  }
}
