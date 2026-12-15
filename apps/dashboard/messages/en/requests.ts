// The dashboard's English words for app/requests/page.tsx: the keys every language has.
const requests = {
  title: "Requests",
  intro:
    "What people of your teams asked you through their agents, and what you asked them. Tell your agent \"ask Li for the November numbers\" to ask someone.",
  waitingTitle: "{count, plural, one {An answer waits for you} other {# answers wait for you}}",
  waitingLabel: "answer to {person}",
  asks: "{person} asks you",
  askedPerson: "You asked {person}",
  prepared: "Your agent prepared this answer. What is in the box is what goes out; change it as you like.",
  send: "send",
  sendAlways: "send, and from now on at once",
  refuse: "do not send",
  alwaysAbout:
    "At once: from now on what your agent answers to {person} goes out without you seeing it first. It can hold whatever your agent finds in its memory and files, which includes what was saved from your chats and files you sent it; it does not search your chats. You can take it back below.",
  askedTitle: "Asked of you",
  askedNone: "Nobody asked you anything yet.",
  mineTitle: "Asked by you",
  mineNone: "You asked nobody yet.",
  withdraw: "withdraw",
  answerSent: "the answer",
  answerKept: "what your agent prepared, which was not sent",
  files: "files with it",
  filesGo: "these files go with it when you send it:",
  fileSize: "{kb, number} KB",
  fileBytes: "{n, number} bytes",
  fileGone: "no longer kept",
  fileDrop: "send without it",
  allowedTitle: "Answered at once",
  allowedAbout: "Your agent's answers to these people go out without asking you.",
  askAgain: "ask me again",
  state: {
    open: "not answered yet",
    working: "being prepared",
    waiting: "waits for you",
    sent: "answered",
    refused: "not sent",
    unanswered: "no answer",
    withdrawn: "withdrawn",
    failed: "could not be prepared",
  },
} as const;

export default requests;
