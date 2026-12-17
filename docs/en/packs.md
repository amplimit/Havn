# Capability packs

**English** | [简体中文](../zh/packs.md)

Some agent workloads need capabilities havn doesn't build into core (browser, code interpreter, vendor CLI). Havn provides generic primitives — bind mounts, tmpfs mounts, seccomp allowances — and external capability packs wire them together. Packs live in separate repositories and install under `/opt/havn/<pack>/`. `havn update` lists them but does not update them: run a pack's newer `setup.sh` (see [Upgrading](install.md#upgrading)).

| Pack | Repository | Description |
|------|-----------|-------------|
| Browser | [havn-pack-browser](https://github.com/amplimit/havn-pack-browser) | Playwright CLI + Chromium for web browsing |
| Video | [havn-pack-video](https://github.com/amplimit/havn-pack-video) | The `/watch` skill (claude-video) + ffmpeg: frames, contact sheets and captions of a video, its sound for `transcribe`, clips |
| Semantic | [havn-pack-semantic](https://github.com/amplimit/havn-pack-semantic) | `search_files` and `search_chats`: the workspace's text files and the owner's past chats searched by meaning and by words, in any language (multilingual-e5-small, on the CPU; Havn 0.3.3 or later) |
