# dmgbuild settings for Strata's drag-to-install DMG (see bundle-macos.sh).
#
#   dmgbuild -s scripts/dmg-settings.py -D app=dist/Strata.app Strata dist/Strata.dmg
#
# dmgbuild writes the window layout into the image itself, without Finder or
# AppleScript, so it works the same on a headless CI runner.
import os.path

# Run from the repository root, as bundle-macos.sh does.
app = defines["app"]  # noqa: F821 (dmgbuild provides `defines`)
brand = os.path.join("assets", "brand", "macos")

format = "UDZO"
files = [app]
symlinks = {"Applications": "/Applications"}
icon = os.path.join(brand, "Strata.icns")
badge_icon = None

# A 640 x 400 window: the app on the left, Applications on the right, the
# arrow and caption of background.svg between and under them.
background = os.path.join(brand, "dmg", "background.tiff")
window_rect = ((200, 120), (640, 400))
default_view = "icon-view"
show_status_bar = False
show_tab_view = False
show_toolbar = False
show_pathbar = False
show_sidebar = False
icon_size = 112
text_size = 13
icon_locations = {os.path.basename(app): (170, 190), "Applications": (470, 190)}
