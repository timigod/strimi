# EXPECTATIONS

## Who and where
People watching films and series on an Apple Silicon Mac or a Linux x86_64 desktop.

## Front door
1. Enter the Strimi server address on the computer. Type the six digits shown there into Strimi on your phone.
   Alternatively, use a browser on this computer, an invite or recovery code, or direct Jellyfin sign-in.
   On return, choose a saved server or add one. Every failed connection offers a way back.
2. Browse Home, Continue Watching and Library, or search. Request a missing title.
   Click a title to play the original file immediately from the last synced position.
3. Scrub, switch audio and styled subtitles instantly, then play the next episode.
   Leave playback with progress saved, sound stopped and controls back where they were.

## What good looks like
| Flow | Category leader | Standard |
| --- | --- | --- |
| Direct play | Infuse on Apple TV and Mac | Play the original file across formats without converting it first. |
| Playback | IINA | Use the keyboard to control playback, seek and select tracks. |
| Browsing | Apple TV | Read Home at a glance and pick up a series in one click. |

The film and controls share one window, edge to edge. Controls hide when idle.
A slow server never freezes the window. Artwork arrives without moving the page.

## Their words, and the real names of real things
Use Home, Continue Watching, Library, Search, Request, Resume, Audio and Subtitles.

## What people will really type
Accept server addresses with a path prefix, such as `https://example.org/media`, and spaces around codes.

## Real setup
Test real files on both Mac (Metal) and Linux (Vulkan) with a Strimi account and a direct Jellyfin account.
Check HDR, Dolby Vision, lossless sound, ASS and PGS with compatible hardware and files.

## Cuts
Timi removed the local file player UI on 1 Jan 2027. `--file` remains for test fixtures only.

## Decided by Timi
Pair by phone first. Never open a browser unasked.
Use Blood 0.0.29, native GPU windows (Metal on Mac, Vulkan on Linux) and libmpv to play original media without server transcoding.

## Open forks
None.
