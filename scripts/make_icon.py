"""Draws the app icon (src-tauri/icons/app-icon.png, 1024x1024).

Then generate all platform sizes with:  npx tauri icon src-tauri/icons/app-icon.png
"""

from pathlib import Path

from PIL import Image, ImageDraw

SIZE = 1024
OUT = Path(__file__).resolve().parents[1] / "src-tauri" / "icons" / "app-icon.png"

img = Image.new("RGBA", (SIZE, SIZE), (0, 0, 0, 0))
d = ImageDraw.Draw(img)

# Rounded dark tile, like the overlay itself.
margin = 64
d.rounded_rectangle([margin, margin, SIZE - margin, SIZE - margin], radius=200, fill=(22, 24, 30, 255))

# Two caption lines: a finished one (white) and one still being spoken (green, shorter).
x0 = 190
bar_h = 92
d.rounded_rectangle([x0, 560, SIZE - 190, 560 + bar_h], radius=bar_h // 2, fill=(245, 245, 245, 255))
d.rounded_rectangle([x0, 710, 640, 710 + bar_h], radius=bar_h // 2, fill=(74, 222, 128, 255))

# Speech bubble dots above: "someone is talking".
for i, cx in enumerate((330, 512, 694)):
    r = 58
    shade = (96, 165, 250, 255) if i == 1 else (148, 163, 184, 255)
    d.ellipse([cx - r, 330 - r, cx + r, 330 + r], fill=shade)

OUT.parent.mkdir(parents=True, exist_ok=True)
img.save(OUT)
print("saved", OUT)
