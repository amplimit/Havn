import type { Dictionary } from "@/messages";

const requests = {
  title: "请求",
  intro: "你所在团队的人通过他们的 Agent 向你要的东西，以及你向他们要的。想问谁，就跟你的 Agent 说，例如“去问一下小李 11 月的数字”。",
  waitingTitle: "{count, plural, other {# 条回答等你确认}}",
  waitingLabel: "给 {person} 的回答",
  asks: "{person} 问你",
  askedPerson: "你问 {person}",
  prepared: "这是你的 Agent 拟好的回答。框里是什么，发出去的就是什么，可以直接改。",
  send: "发出",
  sendAlways: "发出，以后直接发",
  refuse: "不发",
  alwaysAbout:
    "以后直接发：从此你的 Agent 给 {person} 的回答不再先给你看，直接发出。回答里可能有你的 Agent 在记忆和文件里找到的任何内容，包括从你的聊天里沉淀下来的记忆和你发给它的文件；它不会去搜你的聊天记录。可以在下方收回。",
  askedTitle: "别人问你的",
  askedNone: "还没有人问过你。",
  mineTitle: "你问别人的",
  mineNone: "你还没有问过别人。",
  withdraw: "撤回",
  answerSent: "回答",
  answerKept: "你的 Agent 拟的回答，没有发出",
  files: "随答复附带的文件",
  filesGo: "发出时会附带这些文件：",
  fileSize: "{kb, number} KB",
  fileBytes: "{n, number} 字节",
  fileGone: "已不再保存",
  fileDrop: "不随答复发出",
  allowedTitle: "直接发出的人",
  allowedAbout: "你的 Agent 给这些人的回答会直接发出，不再问你。",
  askAgain: "以后先问我",
  state: {
    open: "还没有答复",
    working: "正在准备",
    waiting: "等你确认",
    sent: "已答复",
    refused: "没有发出",
    unanswered: "没有答复",
    withdrawn: "已撤回",
    failed: "没能准备出来",
  },
} as const satisfies Dictionary["requests"];

export default requests;
