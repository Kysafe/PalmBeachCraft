"""Regenerate transparent application icons from original JPGs (requires Pillow).
Remove only near-white background connected to an image edge, preserving interior
white details. Source JPG artwork is never overwritten.
Run from any working directory: python tools/prepare_icons.py
"""
from collections import deque
from pathlib import Path
import shutil
from PIL import Image

ROOT = Path(__file__).resolve().parents[1]
SIZES = [(n, n) for n in (16, 24, 32, 48, 64, 128, 256)]


def transparent_background(image):
    image = image.convert('RGBA')
    width, height = image.size
    pixels = image.load()
    removed = bytearray(width * height)
    pending = deque()

    def visit(x, y):
        index = y * width + x
        if removed[index]:
            return
        r, g, b, _ = pixels[x, y]
        if min(r, g, b) >= 235 and max(r, g, b) - min(r, g, b) <= 20:
            removed[index] = 1
            pending.append((x, y))

    for x in range(width):
        visit(x, 0)
        visit(x, height - 1)
    for y in range(height):
        visit(0, y)
        visit(width - 1, y)
    while pending:
        x, y = pending.popleft()
        for nx, ny in ((x-1, y), (x+1, y), (x, y-1), (x, y+1)):
            if 0 <= nx < width and 0 <= ny < height:
                visit(nx, ny)
    for y in range(height):
        for x in range(width):
            if removed[y * width + x]:
                pixels[x, y] = (0, 0, 0, 0)
    return image


def main():
    folder = ROOT / 'assets/branding'
    for name in ('Icon', 'ServerIcon'):
        with Image.open(folder / f'{name}.jpg') as original:
            image = transparent_background(original)
        image.save(folder / f'{name}.png')
        image.save(folder / f'{name}.ico', sizes=SIZES)
    shutil.copy2(folder / 'Icon.ico', ROOT / 'launcher/Icon.ico')


if __name__ == '__main__':
    main()
