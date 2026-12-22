#!/usr/bin/env python3
"""Generates contrib/t1-webcam/camera-off.png and camera-starting.png: what browsers get from
the virtual webcam while there's no picture. The text is there twice, plain and mirrored, so it can be read by
others in a call and in your own mirrored view. In Adwaita Sans (SIL OFL 1.1).

Run from the project root: python3 tools/webcam_card.py
"""
from PIL import Image, ImageDraw, ImageFont, ImageOps

FONT = "/usr/share/fonts/Adwaita/AdwaitaSans-Regular.ttf"
SIZE = (1280, 720)
BACKGROUND = (30, 33, 44)
CARDS = {
    "camera-off": ("Camera is off", "Tap the camera button on the Touch Bar to turn it on"),
    "camera-starting": ("Camera is starting", "One moment"),
}


def card(name, title, text):
    lines = [
        (title, 68, "Bold", (255, 255, 255), 130),
        (text, 34, "Regular", (200, 204, 216), 215),
    ]
    half = Image.new("RGB", (SIZE[0], SIZE[1] // 2), BACKGROUND)
    draw = ImageDraw.Draw(half)
    draw.rectangle((600, 62, 680, 66), fill=(224, 92, 84))
    for text, size, weight, colour, middle in lines:
        face = ImageFont.truetype(FONT, size)
        face.set_variation_by_name(weight)
        draw.text((SIZE[0] // 2, middle), text, font=face, fill=colour, anchor="mm")
    image = Image.new("RGB", SIZE, BACKGROUND)
    image.paste(half, (0, 0))
    image.paste(ImageOps.mirror(half), (0, SIZE[1] // 2))
    ImageDraw.Draw(image).line((240, 360, 1040, 360), fill=(62, 66, 80), width=2)
    image.save(f"contrib/t1-webcam/{name}.png", optimize=True)


for name, words in CARDS.items():
    card(name, *words)
