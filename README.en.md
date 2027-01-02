# Devchievements

[简体中文](README.md) | English

Achievements for Developers: a local-first Windows app that turns your Git commits into
permanent achievements, daily ranks and streaks. Your activity data stays on your computer.

> Independent third-party software. Not affiliated with, endorsed by or sponsored by GitHub.

## Install

Windows 10 / 11 only. Run `Devchievements_1.0.0_x64-setup.exe`; no administrator rights needed.
The installer is not code-signed, so SmartScreen may warn you. Check that the file came from this
repository's releases page, then choose **More info** and **Run anyway**.

## First steps

The setup wizard opens on first launch. Confirm the email you commit with, enter the path of a
repository to install the Git hook, and optionally import past commits. Then make a commit.
To add another repository later, choose **Re-run setup** in Settings.

## Good to know

- Ordinary commits only play a sound. A popup appears for a permanent achievement or a rank-up.
- Empty commits and merge commits are not counted.
- Uninstalling keeps your data in `%LOCALAPPDATA%\devchievements`. Delete that folder to remove it.
- The browser extension (Chrome, Edge) comes with the installer and is optional. Load it by hand: open
  `chrome://extensions` or `edge://extensions`, turn on developer mode, choose **Load unpacked**, and
  pick the extension folder that the app's **About** page opens.

License: [GPL-3.0-or-later](LICENSE)
