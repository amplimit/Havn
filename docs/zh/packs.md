# 能力包
<a id="capability-packs"></a>

[English](../en/packs.md) | **简体中文**

某些 Agent 工作负载需要兰亭未内置于核心的能力（浏览器、代码解释器、厂商 CLI）。兰亭提供通用原语——bind mount、tmpfs mount、seccomp 放行——由外部能力包将它们组合起来。能力包位于独立的仓库中，安装在 `/opt/lanting/<pack>/` 下。`lanting update` 会列出它们但不会更新它们：请运行能力包较新版本的 `setup.sh`（见[升级](install.md#upgrading)）。

| 能力包 | 仓库 | 描述 |
|------|-----------|-------------|
| Browser | [lanting-pack-browser](https://github.com/amplimit/lanting-pack-browser) | Playwright CLI + Chromium，用于网页浏览 |
| Video | [lanting-pack-video](https://github.com/amplimit/lanting-pack-video) | `/watch` 技能（claude-video）+ ffmpeg：视频的帧、缩略图拼图和字幕，提取声音供 `transcribe` 转写，以及截取片段 |
| Semantic | [lanting-pack-semantic](https://github.com/amplimit/lanting-pack-semantic) | `search_files` 和 `search_chats`：按含义和词语搜索工作区的文本文件和所有者过去的聊天，支持任何语言（multilingual-e5-small，在 CPU 上运行；需要兰亭 0.3.3 或更高版本） |
