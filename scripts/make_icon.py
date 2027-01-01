"""Build the app icon from the generated artwork.

assets/icon-art.png (broom and tile on a dark ground) -> assets/icon-source.png, src/broom.png
Cuts out the subject and sets it on a macOS icon plate: an 824 px rounded
square centred on a 1024 px canvas.
"""
import os

import numpy as np
from PIL import Image, ImageChops, ImageDraw, ImageFilter

ASSETS = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "assets")
S = 1024
PLATE = 824
RADIUS = 186
SUBJECT = 600  # longest side of the subject on the plate
LIME = np.array([210, 247, 80], float)


def cut_out(art):
    pixels = np.asarray(art.convert("RGB"), float)
    value = pixels.max(axis=2)
    alpha = np.clip((value - 52) / (84 - 52), 0, 1)

    # Keep only the broom and the tile: large, connected, bright shapes.
    solid = Image.fromarray(((alpha > 0.5) * 255).astype("uint8"))
    keep = Image.new("L", art.size, 0)
    while True:
        box = solid.getbbox()
        if not box:
            break
        row = np.asarray(solid)[box[1]]
        seed = (int(np.argmax(row == 255)), box[1])
        ImageDraw.floodfill(solid, seed, 128)
        shape = solid.point(lambda v: 255 if v == 128 else 0)
        if shape.histogram()[255] > 8000:
            keep = ImageChops.lighter(keep, shape)
        solid = solid.point(lambda v: 255 if v == 255 else 0)
    near = np.asarray(keep.filter(ImageFilter.MaxFilter(7)), float) / 255
    alpha *= near
    # The shaded undersides are noisy, so round the outline off a little.
    soft = Image.fromarray((alpha * 255).astype("uint8"))
    soft = soft.filter(ImageFilter.MedianFilter(9)).filter(ImageFilter.GaussianBlur(2.2))
    alpha = np.clip((np.asarray(soft, float) / 255 - 0.5) / 0.44 + 0.3, 0, 1)

    # Take the old dark ground out of the soft edge pixels.
    ground = np.median(pixels[value < 52], axis=0)
    a = np.maximum(alpha, 0.05)[..., None]
    colour = np.clip((pixels - (1 - a) * ground) / a, 0, 255)

    # Lift the lit lime to the exact brand lime and the white to a clean white.
    lime = (colour[..., 1] - colour[..., 2]) > 45
    lit = lime & (alpha == 1)
    gain = LIME / np.percentile(colour[lit], 80, axis=0)
    colour[lime] *= gain
    white = ~lime & (alpha == 1)
    gain = np.array([250, 249, 243]) / np.percentile(colour[white], 80, axis=0)
    colour[~lime] *= gain

    out = np.dstack([np.clip(colour, 0, 255), alpha * 255]).astype("uint8")
    image = Image.fromarray(out, "RGBA")
    return image.crop(image.getchannel("A").getbbox())


def shadow(alpha, offset, blur, strength):
    mask = Image.new("L", (S, S), 0)
    mask.paste(alpha, (0, offset))
    mask = mask.filter(ImageFilter.GaussianBlur(blur)).point(lambda v: int(v * strength))
    layer = Image.new("RGBA", (S, S), (0, 0, 0, 255))
    layer.putalpha(mask)
    return layer


def main():
    m = (S - PLATE) // 2
    big = Image.new("L", (S * 4, S * 4), 0)
    ImageDraw.Draw(big).rounded_rectangle(
        [m * 4, m * 4, (S - m) * 4 - 1, (S - m) * 4 - 1], radius=RADIUS * 4, fill=255)
    plate_mask = big.resize((S, S), Image.Resampling.LANCZOS)

    t = np.linspace(0, 1, S)[:, None, None]
    ramp = np.array([46, 52, 40]) * (1 - t) + np.array([15, 17, 13]) * t
    plate = Image.fromarray(np.repeat(ramp, S, axis=1).round().astype("uint8"), "RGB").convert("RGBA")

    subject = cut_out(Image.open(os.path.join(ASSETS, "icon-art.png")))
    # The app's empty screen shows the same broom without the plate.
    art = subject.copy()
    art.thumbnail((440, 440), Image.Resampling.LANCZOS)
    art.save(os.path.join(ASSETS, "..", "src", "broom.png"))

    scale = SUBJECT / max(subject.size)
    subject = subject.resize([round(side * scale) for side in subject.size], Image.Resampling.LANCZOS)
    layer = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    layer.paste(subject, ((S - subject.width) // 2, (S - subject.height) // 2))

    alpha = layer.getchannel("A")
    plate.alpha_composite(shadow(alpha, 26, 30, 0.55))
    plate.alpha_composite(shadow(alpha, 8, 8, 0.4))
    plate.alpha_composite(layer)

    # A hairline of light along the top edge keeps the plate visible on dark docks.
    inner = Image.new("L", (S, S), 0)
    inner.paste(plate_mask, (0, 3))
    edge = ImageChops.subtract(plate_mask, inner).point(lambda v: int(v * 0.22))
    light = Image.new("RGBA", (S, S), (255, 255, 255, 255))
    light.putalpha(edge)
    plate.alpha_composite(light)
    plate.putalpha(plate_mask)

    icon = shadow(plate_mask, 10, 12, 0.3)
    icon.alpha_composite(plate)
    out = os.path.join(ASSETS, "icon-source.png")
    icon.save(out)
    print("Wrote", os.path.normpath(out))


if __name__ == "__main__":
    main()
