# Dictagram for Linux (X11)

Private, offline voice typing. Hold **Right Ctrl**, speak, let go: the text lands where you were typing.

A Linux port of [Evilenor/Dictagram](https://github.com/Evilenor/Dictagram) (Windows), on Telegram's
open-source [TinyASR](https://huggingface.co/TelegramMessenger/TinyASR) models. Made for XFCE on X11.

## Install

**Download** (x86_64, built on Ubuntu 26.04): take the `.tar.gz` from the
[latest release](https://github.com/pashol/Dictagram/releases/latest), unpack it and run `./install.sh`.

**From source:**

Needs Rust, plus `parec` and `pactl` (pulseaudio-utils), `zenity`, `notify-send`, `xdg-open`, and
`ffmpeg` for video files.

    ./install.sh

The first start asks which languages to download (about 35 MB each).

## Use

| Do this | To |
|---|---|
| Hold Right Ctrl | talk, release to paste |
| Tap Right Ctrl twice | keep listening hands-free |
| Ctrl + Shift + Space | start and finish |
| Escape | throw the dictation away |

Locking the screen or going to sleep ends a dictation; its words are copied, never typed.

`dictagram --toggle` starts or ends dictation (for your own shortcuts), `dictagram --quit` stops it.
Terminals are pasted into with Ctrl + Shift + V.

Models are in `~/.local/share/dictagram/models`, settings and history in `~/.config/dictagram`.

## Differences from the Windows version

- It does not search a window for a text box: the text goes where the cursor is.
- No self-update; no Caps Lock talk key.
- X11 only, not Wayland.

GPL-3.0-or-later. Not affiliated with or endorsed by Telegram.
