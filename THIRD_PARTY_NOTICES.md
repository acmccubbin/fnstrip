# Third-party notices

fnstrip's own code is under the MIT license in `LICENSE`. It also contains the material
below. The source fonts and vector files are not shipped; `src/stock_icons.rs`,
`src/stock_labels.rs`, `src/overlay_labels.rs`, `src/value_glyphs.rs`, `src/text_glyphs.rs` and `src/text_more.rs` hold alpha masks
generated from them.

## T1Bridge

Most of `src/` started as a copy of the `t1-touchbar` crate of
[T1Bridge v0.1.12](https://github.com/standardagents/t1bridge), and fnstrip depends on its
`t1-platform` and `t1-touchbar-hw` crates. MIT license, in `LICENSES/t1bridge-MIT.txt`.

## Cupertino Icons and Myna UI Icons

Inherited from T1Bridge's renderer:

- [Cupertino Icons 1.0.9](https://pub.dev/packages/cupertino_icons/versions/1.0.9): `assets/CupertinoIcons.ttf`.
- [Myna UI Icons, revision 8aae6f5](https://github.com/praveenjuge/mynaui-icons/tree/8aae6f585ae935721cf0009d0142f32e93577779): `icons-solid/keyboard-brightness-low.svg` and `keyboard-brightness-high.svg`.

Cupertino Icons: Copyright (c) 2016 Vladimir Kharlampidi

Myna UI Icons: Copyright (c) Praveen Juge

Both are used under the MIT License:

Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation files (the "Software"), to deal in the Software without restriction, including without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.

## Project page fonts

`docs/site/fonts/` holds the Latin subsets of [Inter](https://github.com/rsms/inter) and
[JetBrains Mono](https://github.com/JetBrains/JetBrainsMono) as WOFF2, as served by Google
Fonts, for the project page.

Inter: Copyright (c) 2016 The Inter Project Authors (https://github.com/rsms/inter)

JetBrains Mono: Copyright 2020 The JetBrains Mono Project Authors
(https://github.com/JetBrains/JetBrainsMono)

Both are under the SIL Open Font License 1.1, whose full text is in the next section.

## Fonts: Inter and Adwaita Sans

Key labels inherited from T1Bridge use [Inter 4.1](https://github.com/rsms/inter/releases/tag/v4.1)
(`extras/otf/Inter-Medium.otf`). The meters' and sliders' digits use
[Adwaita Sans](https://gitlab.gnome.org/GNOME/adwaita-fonts) 51.0 Medium, via
`tools/value_glyphs.py`, and so does the text the bar writes itself (the About page,
`src/text_glyphs.rs`, `src/text_more.rs`), via `tools/text_glyphs.py`; the webcam's "Camera is
off" card uses it too, via `tools/webcam_card.py`; the startup animation's "fnstrip" wordmark
uses Adwaita Sans Bold, via `tools/wordmark.py`.

Inter: Copyright (c) 2016 The Inter Project Authors (https://github.com/rsms/inter)

Adwaita Sans:

Copyright (c) 2016, The Inter Project Authors (https://github.com/rsms/inter)
Copyright (c) 2015-2025, Renzhi Li (aka. Belleve Invis, belleve@typeof.net)
Copyright (c) 2025, Jamie Gravendeel (https://jamie.garden)
Copyright (c) 2025, Florian Müllner

Both are licensed under the SIL Open Font License, Version 1.1:

SIL OPEN FONT LICENSE Version 1.1 - 26 February 2007

### Preamble

The goals of the Open Font License (OFL) are to stimulate worldwide development of collaborative font projects, to support the font creation efforts of academic and linguistic communities, and to provide a free and open framework in which fonts may be shared and improved in partnership with others.

The OFL allows the licensed fonts to be used, studied, modified and redistributed freely as long as they are not sold by themselves. The fonts, including any derivative works, can be bundled, embedded, redistributed and/or sold with any software provided that any reserved names are not used by derivative works. The fonts and derivatives, however, cannot be released under any other type of license. The requirement for fonts to remain under this license does not apply to any document created using the fonts or their derivatives.

### Definitions

"Font Software" refers to the set of files released by the Copyright Holder(s) under this license and clearly marked as such. This may include source files, build scripts and documentation.

"Reserved Font Name" refers to any names specified as such after the copyright statement(s).

"Original Version" refers to the collection of Font Software components as distributed by the Copyright Holder(s).

"Modified Version" refers to any derivative made by adding to, deleting, or substituting -- in part or in whole -- any of the components of the Original Version, by changing formats or by porting the Font Software to a new environment.

"Author" refers to any designer, engineer, programmer, technical writer or other person who contributed to the Font Software.

### Permission and conditions

Permission is hereby granted, free of charge, to any person obtaining a copy of the Font Software, to use, study, copy, merge, embed, modify, redistribute, and sell modified and unmodified copies of the Font Software, subject to the following conditions:

1. Neither the Font Software nor any of its individual components, in Original or Modified Versions, may be sold by itself.
2. Original or Modified Versions of the Font Software may be bundled, redistributed and/or sold with any software, provided that each copy contains the above copyright notice and this license. These can be included either as stand-alone text files, human-readable headers or in the appropriate machine-readable metadata fields within text or binary files as long as those fields can be easily viewed by the user.
3. No Modified Version of the Font Software may use the Reserved Font Name(s) unless explicit written permission is granted by the corresponding Copyright Holder. This restriction only applies to the primary font name as presented to the users.
4. The name(s) of the Copyright Holder(s) or the Author(s) of the Font Software shall not be used to promote, endorse or advertise any Modified Version, except to acknowledge the contribution(s) of the Copyright Holder(s) and the Author(s) or with their explicit written permission.
5. The Font Software, modified or unmodified, in part or in whole, must be distributed entirely under this license, and must not be distributed under any other license. The requirement for fonts to remain under this license does not apply to any document created using the Font Software.

### Termination

This license becomes null and void if any of the above conditions are not met.

### Disclaimer

THE FONT SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO ANY WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE, NONINFRINGEMENT OF COPYRIGHT, PATENT, TRADEMARK, OR OTHER RIGHT. IN NO EVENT SHALL THE COPYRIGHT HOLDER BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, INCLUDING ANY GENERAL, SPECIAL, INDIRECT, INCIDENTAL, OR CONSEQUENTIAL DAMAGES, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF THE USE OR INABILITY TO USE THE FONT SOFTWARE OR FROM OTHER DEALINGS IN THE FONT SOFTWARE.
