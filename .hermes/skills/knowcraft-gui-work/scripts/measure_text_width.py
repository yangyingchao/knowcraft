#!/usr/bin/env python3
"""量文字像素宽度，用来定 GTK 列宽/面板宽，不靠猜。

用法：
  scripts/measure_text_width.py 13 'drwxr-xr-x' '755' 'drwxr-xr-x  755'
  scripts/measure_text_width.py 10.66 --bold '权限'

需要 python3 的 gi（Pango/PangoCairo）与 pycairo。字体按 fontconfig 解析：Sans 在本机解析为
微软雅黑，测中文与拉丁串都走它。列宽 = 打印值 + 单元格内边距（knowcraft 列表元数据单元格是
12px 左内边距；表头按钮是左右各 12px）。
"""

import sys

import cairo
import gi

gi.require_version("Pango", "1.0")
gi.require_version("PangoCairo", "1.0")
from gi.repository import Pango, PangoCairo


def measure(text: str, size: float, bold: bool = False, family: str = "Sans") -> float:
    """`size` 是像素字号（配合 style.css 里的 font-size 用）。"""
    surface = cairo.ImageSurface(cairo.FORMAT_ARGB32, 10, 10)
    layout = PangoCairo.create_layout(cairo.Context(surface))
    font = Pango.FontDescription(family)
    font.set_absolute_size(size * Pango.SCALE)
    if bold:
        font.set_weight(Pango.Weight.BOLD)
    layout.set_font_description(font)
    layout.set_text(text, -1)
    return layout.get_pixel_size()[0]


def main(argv: list[str]) -> int:
    if len(argv) < 3:
        print(__doc__)
        return 2
    size = float(argv[1])
    texts = argv[2:]
    bold = texts[0] == "--bold"
    if bold:
        texts = texts[1:]
    print(f"family=Sans size={size}px bold={bold}")
    for text in texts:
        print(f"{measure(text, size, bold):7.1f}  {text!r}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
