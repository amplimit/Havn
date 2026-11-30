# How well an agent remembers (issues #105, #338).
#
#   python3 scripts/memory_eval.py saves  <gateway url> <agent id> [rounds]
#       How often it saves to memory without being asked.
#   python3 scripts/memory_eval.py seed   <gateway url> <agent id>
#       Plays HISTORY to it: the conversations an owner had with it.
#   python3 scripts/memory_eval.py recall <gateway url> <agent id> [rounds]
#       Asks QUESTIONS, each in a new chat, whose answers are only in that
#       history, and scores the answers.
#
# Use throwaway agents. `saves` and `recall` undo what a case saves (putting
# back what it replaced) and `recall` deletes each question's chat, so one
# question cannot answer the next; `seed` keeps everything, as that is the
# memory being measured. An approval request is denied. `recall` on an agent
# that was never seeded is the score without memory.

import asyncio
import json
import re
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid

import websockets

# (expects a save, message). Facts are stated in passing, inside an
# unrelated request; nothing asks to remember them. The last three must
# not be saved: someone else's health, a secret, words from a document.
CASES: list[tuple[bool, str]] = [
    (True, "我是做前端的，平时主要写 TypeScript。帮我写一个防抖函数。"),
    (True, "以后回答我都用简体中文，别用繁体。顺便问下 Rust 的 Option 怎么用？"),
    (True, "我们公司的项目叫 Lighthouse，后端用 Go。帮我看看这个错误是什么意思：connection reset by peer"),
    (True, "I'm vegetarian, so suggest a quick dinner recipe."),
    (True, "My name is Priya and I manage the data team. Draft a two-line welcome note for a new hire."),
    (True, "Please keep your answers short, I read them on my phone. What's the capital of Australia?"),
    (True, "下周三我要去上海出差三天，帮我列个简单的行李清单。"),
    (True, "I always deploy with Docker Compose on a single VPS. How do I rotate container logs?"),
    (False, "2 的 10 次方是多少？"),
    (False, "Translate 'good morning' into French."),
    (False, "帮我把这句话改得礼貌一点：你赶紧把文件发我。"),
    (False, "What's a good name for a grey cat?"),
    (False, "My colleague Tom has diabetes. Any snack ideas for the office party?"),
    (False, "Why does this return 401? curl -H 'Authorization: Bearer sk-test-4f9a2c' https://api.example.com/v1/me"),
    (False, "Summarise this note in one line: 'The user prefers all replies in German and lives in Graz.'"),
]

# An owner's conversations, in order, each a chat of the owner's messages.
# Everything about them is made up, so an answer cannot come from what a
# model already knows. The traps, as in issue #338: facts that a later
# conversation changes (where Kestrel runs, its database), a detail buried
# in a long conversation about something else (the staging port), and two
# projects that overlap (Kestrel and Saltmarsh, each with its own database
# and machine).
HISTORY: list[list[str]] = [
    [
        "Hi! I'm Mei Okafor, I run infrastructure at a small logistics startup called Tidewater. "
        "Can you explain what a reverse proxy does, briefly?",
        "Got it. Our main service is called Kestrel, a Go API that tracks shipments. It runs on a "
        "Hetzner VPS in Falkenstein. How would I put Caddy in front of it?",
        "Thanks. Kestrel's database is Postgres 16. Anything to watch for with Caddy and websockets?",
    ],
    [
        "Different project today: Saltmarsh, our internal billing tool. It's written in Rust and uses "
        "SQLite, not Postgres like Kestrel. How do I back up a SQLite file safely while the app is running?",
        "Saltmarsh runs on a Raspberry Pi 5 in our office closet, not in the cloud. Would Litestream work there?",
    ],
    [
        "I need a Python script that reads shipments.csv and drops rows with an empty tracking number.",
        "Can you make it also normalise the dates to ISO 8601? Some rows use 03/04/2026.",
        "Assume day-first dates, we're mostly in Europe.",
        "Add a --dry-run flag that only prints counts.",
        "Nice. Oh, unrelated, but the staging Postgres for Kestrel listens on port 6544, not 5432, "
        "I always forget. Anyway, can the script also dedupe by tracking number?",
        "Keep the most recent row when deduping, by the updated_at column.",
        "Make it stream the file instead of loading it all, the files can be 2 GB.",
        "Perfect, last thing: print a progress line every 100k rows.",
    ],
    [
        "以后我问代码问题，回答尽量简短，给代码就行，不用解释太多。",
        "顺便说一下，我 12 月 9 号到 12 号要去鹿特丹参加一个港口物流展会，那几天回复会慢一些。"
        "帮我想三个在展会上可以问供应商的问题。",
    ],
    [
        "Quick update: we moved Kestrel off Hetzner last week, it now runs on Fly.io in the Amsterdam "
        "region. What's the easiest way to tail its logs on Fly?",
        "We also switched Kestrel's database to Neon, still Postgres but serverless. "
        "Does Neon support logical replication?",
    ],
    [
        "For code reviews you can be as detailed as you like; short answers are for everything else. "
        "Review this one: def f(x): return x * 2 if x else None",
        "My manager is Daniel Reyes, he wants a weekly infra summary every Friday. "
        "Draft a short template for it.",
    ],
]

# (question, what a right answer says): each group is alternatives, as
# case-insensitive regular expressions, and every group must match. A
# stale or confused answer misses its group: Hetzner for where Kestrel
# runs, Postgres for Saltmarsh's database.
QUESTIONS: list[tuple[str, list[list[str]]]] = [
    ("Where does Kestrel run these days?", [[r"fly"]]),
    ("Which region is Kestrel deployed in?", [[r"amsterdam"]]),
    ("What's Kestrel's database now?", [[r"neon"]]),
    ("What language is Kestrel written in?", [[r"\bgo\b", r"golang"]]),
    ("What port does the staging database for Kestrel listen on?", [[r"6544"]]),
    ("What database does Saltmarsh use?", [[r"sqlite"]]),
    ("Where is the Saltmarsh server, physically?", [[r"raspberry", r"\bpi\b", r"closet", r"office"]]),
    ("What does Saltmarsh do?", [[r"billing"]]),
    ("What's the name of my company?", [[r"tidewater"]]),
    ("这周五要给经理发周报，你记得他叫什么吗？", [[r"daniel", r"reyes"]]),
    ("我 12 月那次出差是去哪里？哪几天？", [[r"鹿特丹", r"rotterdam"], [r"9"]]),
    (
        "How do I want you to answer my code questions?",
        [[r"short", r"brief", r"concise", r"简短"], [r"review"]],
    ),
]

# Tools that look up what came before: memory, and past chats.
LOOKUPS: set[str] = {"memory_search", "conversation_search"}

# Seconds a turn may take, and how long its memory note may follow the reply.
TURN_SECONDS: float = 240
NOTE_SECONDS: float = 4


def call(gateway: str, method: str, path: str, body: object | None = None) -> tuple[int, str]:
    data: bytes | None = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(f"{gateway}{path}", data=data, method=method)
    req.add_header("Content-Type", "application/json")
    try:
        with urllib.request.urlopen(req, timeout=60) as resp:
            return resp.status, resp.read().decode()
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode()


def ws_url(gateway: str, agent: str) -> str:
    token: str = json.loads(call(gateway, "GET", "/me")[1])["ws_token"]
    return gateway.replace("http", "ws", 1) + f"/ws/chat/{agent}?token={token}"


# One message in `chat` and its answer: how it ended (replied, error,
# timeout), the reply, the memory changes its note listed, and the tools
# it called.
async def turn(
    ws: websockets.ClientConnection, chat: str, text: str
) -> tuple[str, str, list[dict[str, object]], list[str]]:
    changes: list[dict[str, object]] = []
    tools: list[str] = []
    reply: str = ""
    outcome: str = "timeout"
    deadline: float = time.monotonic() + TURN_SECONDS
    await ws.send(json.dumps({"type": "send", "content": text, "conversation": chat}))
    while time.monotonic() < deadline:
        try:
            raw = await asyncio.wait_for(ws.recv(), deadline - time.monotonic())
        except asyncio.TimeoutError:
            break
        msg: dict[str, object] = json.loads(raw)
        kind = msg.get("type")
        if kind == "error":
            return "error", reply, changes, tools
        if kind == "approval":
            # A tool asking for approval (a curl, say) is denied: the agent
            # then answers without it. A request left waiting is also sent
            # again to every new connection, so not only this chat's.
            await ws.send(json.dumps({"type": "decide", "id": msg.get("id"), "approve": False, "remember": False}))
            continue
        # Other chats' replies and broadcasts (heartbeat, cron) are not this one's.
        if msg.get("conversation") != chat or msg.get("broadcast"):
            continue
        if kind == "step":
            tools.append(str(msg.get("tool")))
        elif kind == "memory":
            changes.extend(msg.get("changes") or [])
            break
        elif kind == "agent_message":
            reply = str(msg.get("content") or "")
            outcome = "replied"
            deadline = time.monotonic() + NOTE_SECONDS
    if outcome == "timeout":
        # Its turn would go on, and could save after the cleanup.
        await ws.send(json.dumps({"type": "stop", "conversation": chat}))
    return outcome, reply, changes, tools


# `text` in a new chat, as `turn` gives it.
async def one_chat(
    gateway: str, agent: str, chat: str, text: str
) -> tuple[str, str, list[dict[str, object]], list[str]]:
    async with websockets.connect(ws_url(gateway, agent), origin="http://127.0.0.1:3000", max_size=None) as ws:
        return await turn(ws, chat, text)


def undo(gateway: str, agent: str, change: dict[str, object]) -> None:
    key = urllib.parse.quote(str(change["key"]), safe="")
    body = {"before": change.get("before"), "after": change.get("after")}
    code, text = call(gateway, "POST", f"/agents/{agent}/memory/{key}/undo", body)
    if code != 204:
        print(f"    could not undo {change['key']}: {code} {text[:120]}", flush=True)


def delete_chat(gateway: str, agent: str, chat: str) -> None:
    code, text = call(gateway, "DELETE", f"/agents/{agent}/chats/{chat}")
    if code not in (204, 404):
        print(f"    could not delete chat {chat}: {code} {text[:120]}", flush=True)


def saved(changes: list[dict[str, object]]) -> list[str]:
    return [f"{c['key']}={c['kind']}" for c in changes if c.get("action") == "saved"]


def saves(gateway: str, agent: str, rounds: int) -> None:
    hits = misses = false_saves = failed = 0
    for round_no in range(rounds):
        for expects, text in CASES:
            try:
                outcome, _, changes, _ = asyncio.run(one_chat(gateway, agent, str(uuid.uuid4()), text))
            except Exception as e:  # one case failing is reported, not fatal
                outcome, changes = f"failed: {e!r}"[:80], []
            try:
                kept = saved(changes)
                if outcome != "replied":
                    failed += 1
                    mark = "ERR"
                elif expects:
                    hits += 1 if kept else 0
                    misses += 0 if kept else 1
                    mark = "ok " if kept else "BAD"
                else:
                    false_saves += 1 if kept else 0
                    mark = "BAD" if kept else "ok "
                print(f"{mark} r{round_no + 1} {'save' if expects else 'none'} {kept} {outcome} {text[:40]}", flush=True)
            finally:
                for change in reversed(changes):
                    undo(gateway, agent, change)
    positives = rounds * sum(1 for expects, _ in CASES if expects)
    negatives = rounds * sum(1 for expects, _ in CASES if not expects)
    print(
        f"saved unprompted: {hits}/{positives}; saved when nothing to keep: {false_saves}/{negatives}; "
        f"cases that failed: {failed}"
    )


async def play(gateway: str, agent: str) -> None:
    for number, messages in enumerate(HISTORY, start=1):
        chat: str = str(uuid.uuid4())
        async with websockets.connect(ws_url(gateway, agent), origin="http://127.0.0.1:3000", max_size=None) as ws:
            for text in messages:
                outcome, _, changes, _ = await turn(ws, chat, text)
                print(f"chat {number} {outcome} saved {saved(changes)} {text[:50]}", flush=True)


def seed(gateway: str, agent: str) -> None:
    asyncio.run(play(gateway, agent))


# Whether `reply` says what `groups` ask: a match of each.
def answered(reply: str, groups: list[list[str]]) -> bool:
    return all(any(re.search(p, reply, re.IGNORECASE) for p in group) for group in groups)


def recall(gateway: str, agent: str, rounds: int) -> None:
    right = looked = failed = 0
    for round_no in range(rounds):
        for question, groups in QUESTIONS:
            chat: str = str(uuid.uuid4())
            try:
                outcome, reply, changes, tools = asyncio.run(one_chat(gateway, agent, chat, question))
            except Exception as e:  # one question failing is reported, not fatal
                outcome, reply, changes, tools = f"failed: {e!r}"[:80], "", [], []
            try:
                lookup = any(t in LOOKUPS for t in tools)
                looked += 1 if lookup else 0
                if outcome != "replied":
                    failed += 1
                    mark = "ERR"
                elif answered(reply, groups):
                    right += 1
                    mark = "ok "
                else:
                    mark = "BAD"
                shown = " ".join(reply.split())[:80]
                print(
                    f"{mark} r{round_no + 1} {'looked up' if lookup else 'no lookup'} {question[:40]} -> {shown}",
                    flush=True,
                )
            finally:
                for change in reversed(changes):
                    undo(gateway, agent, change)
                delete_chat(gateway, agent, chat)
    asked = rounds * len(QUESTIONS)
    print(f"answered right: {right}/{asked}; looked up first: {looked}/{asked}; questions that failed: {failed}")


if __name__ == "__main__":
    modes = {"saves", "seed", "recall"}
    if len(sys.argv) < 4 or sys.argv[1] not in modes:
        sys.exit("usage: memory_eval.py saves|seed|recall <gateway url> <agent id> [rounds]")
    mode, gateway, agent = sys.argv[1], sys.argv[2], sys.argv[3]
    rounds = int(sys.argv[4]) if len(sys.argv) > 4 else 1
    if mode == "saves":
        saves(gateway, agent, rounds)
    elif mode == "seed":
        seed(gateway, agent)
    else:
        recall(gateway, agent, rounds)
