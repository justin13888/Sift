# /// script
# requires-python = ">=3.10"
# dependencies = [
#     "dmgbuild==1.6.7",
#     "ds_store==1.3.4",
#     "mac_alias==2.2.4",
# ]
# ///
"""The DMG window (#132): what `dmgbuild` writes, read by `mise run dmg`.

The block above is the one place the tool and both its dependencies are pinned. `mise-tasks/dmg`
and `mise-tasks/dmg-check` hand this file to `uv` as their requirements, so the writer and the
reader use the same versions.

dmgbuild stays on 1.6.7 because it assembles the image with `hdiutil`, as every image released
so far was, partition map included. 2.0.0 moves to `diskutil`, drops the partition map and
needs macOS 14; Sift's floor is macOS 13 (D-46), and no image of that form has been opened there.
1.6.7 does not notice a file it failed to copy, which is one reason `dmg-check` compares the app
in the image with the one it was given.

A fixed layout with no background art: the drag gesture is the two icons side by side.
`mise-tasks/dmg-check` states the same values itself rather than importing them, so a change here
that nobody meant fails there.
"""

import os.path

# dmgbuild runs this file with `defines` holding its `-D` arguments.
app = defines["app"]  # noqa: F821

format = "UDZO"
filesystem = "HFS+"

files = [(app, os.path.basename(app))]
symlinks = {"Applications": "/Applications"}

# The origin is where the window opens on the screen; the second pair is its size.
window_rect = ((200, 120), (540, 380))
default_view = "icon-view"
show_toolbar = False
show_sidebar = False
show_status_bar = False
show_tab_view = False
show_pathbar = False

arrange_by = None
icon_size = 128
text_size = 13
# Icon centres, from the window's top left: the app on the left, its destination on the right.
icon_locations = {
    os.path.basename(app): (140, 160),
    "Applications": (400, 160),
}
