// The dashboard's Chinese words for /media.
import type { Dictionary } from "@/messages";

const media = {
  title: "媒体",
  intro: "为 Agent 生成图片、转写语音、看视频的模型和服务。由网关调用，Agent 拿不到密钥。改动立即生效；新增的工具在 Agent 下次启动后可用。",
  readOnly: "只有网关的运维者可以更改这些；启用 trust_header 时，在 config.toml 中设置。",
  off: "未启用",
  on: "已启用",
  save: "保存",
  saving: "保存中…",
  saved: "已保存。",
  turnedOff: "已停用。",
  waiting: "config.toml 里的设置和网关正在使用的不一样，重启网关后生效。",
  turnOff: "停用",
  conflict: "设置在你打开页面之后改过，现在显示的是最新的。",
  check: "测试一下",
  checking: "测试中…",
  checkCosts: "按已保存的设置，用你的凭据发送一次很短的请求。",
  worked: "可以正常使用。",
  failed: "没有成功：{why}",
  said: "它的回答：{said}",
  model: "模型",
  images: {
    title: "生成图片",
    body: "启用后，Agent 会有 <code>generate_image</code> 工具：按描述画图，或修改工作区里的一张图片。",
    modelHint: "写成 提供商:模型，例如 openrouter:google/gemini-nano-banana-3。提供商：{providers}。不需要在模型列表里。",
    perDay: "每个 Agent 每天的张数",
    perDayHint: "图片按张计费。按 UTC 日期计算。",
    made: "它生成的图片",
  },
  transcription: {
    title: "语音转文字",
    body: "启用后，发给 Agent 的语音和音频会转成文字，Agent 也会有 <code>transcribe</code> 工具来转写工作区里的文件。",
    kind: "方式",
    kinds: {
      endpoint: "语音转写服务",
      model: "能听音频的模型",
    },
    baseUrl: "地址",
    baseUrlHint: "OpenAI 兼容服务的地址，写到 /v1 为止：OpenAI、Groq，或你自己的 whisper 服务。",
    keyEnv: "存放密钥的变量名",
    keyEnvHint: "网关环境变量的名称，不是密钥本身。没有设置时不发送密钥。",
    modelHint: "模型列表里能听音频的 OpenRouter 或 Gemini 模型。",
    checkCosts: "按已保存的设置，用网关的密钥发送一秒测试音。",
    heardNothing: "测试音里没有人说话，它也没有听出内容，这是正常的。",
  },
  video: {
    title: "看视频",
    body: "启用后，Agent 会有 <code>watch_video</code> 工具：就工作区里的一段视频提问。",
    modelHint: "模型列表里能看视频的 OpenRouter 或 Gemini 模型。",
    maxMb: "视频大小上限（MB）",
    maxMbHint: "1 到 30。",
  },
} as const satisfies Dictionary["media"];

export default media;
