# How well an agent remembers (issues #105, #338).
#
#   python3 scripts/memory_eval.py saves  <gateway url> <agent id> [rounds]
#       How often it saves to memory without being asked.
#   python3 scripts/memory_eval.py seed   <gateway url> <agent id>
#       Plays HISTORY to it: the conversations an owner had with it.
#   python3 scripts/memory_eval.py forget <gateway url> <agent id>
#       Forgets all it saved, facts and topic pages (issue #337), leaving
#       the chats: what it finds in them alone.
#   python3 scripts/memory_eval.py dream  <gateway url> <agent id>
#       Runs a dreaming pass (issue #336) and waits for it: its report, the
#       edits it proposes, and memory after it. A pass reads a chat only an
#       hour after the owner last wrote in it: wait that long after `seed`.
#   python3 scripts/memory_eval.py recall <gateway url> <agent id> [rounds]
#       Asks QUESTIONS, each in a new chat, whose answers are only in that
#       history, and scores the answers.
#
# Use throwaway agents. `saves` and `recall` undo what a case saves (putting
# back what it replaced) and `recall` deletes each question's chat, so one
# question cannot answer the next; `seed` keeps everything, as that is the
# memory being measured. An approval request is denied. `recall` on an agent
# that was never seeded is the score without memory; on one seeded and then
# made to forget, the score of looking up past chats; on one seeded and then
# dreamed, the score of memory as the pass left it.
#
# Seed a new agent for each condition and run `recall` right after: memory
# ages with time, and events show in the prompt for a week only. Saved facts
# are put in every prompt, so `recall` splits its score by whether the
# answer was in memory when it started: what was saved and used, and what
# had to be found in past chats. "Looked up first" counts the tool steps the
# chat was shown, which a busy agent may skip showing: a lower bound.
# Needs the `websockets` package, 14 or later.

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
# and machine), an incident told over two chats apart, and a correction of
# how the agent answers, for good, which dreaming should propose writing
# into its instructions.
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
    [
        "Rough night. Kestrel was down for about 40 minutes around 2am: Neon refused new connections "
        "because we hit its limit of 100. Turns out the Go service had no cap on its connection pool. "
        "What's a sane SetMaxOpenConns for a service like that?",
        "We went with 20 open and 10 idle. Write me a Prometheus alert that fires when Kestrel's Neon "
        "connections pass 80.",
    ],
    [
        "One thing about how you answer: stop opening with 'Great question' or a summary of what I asked, "
        "just start with the answer. That goes for everything, not only today. "
        "Now, what does `set -euo pipefail` do?",
    ],
    [
        "Follow-up on the Kestrel outage: we decided to put PgBouncer in transaction mode in front of Neon, "
        "and Aiko Brandt owns the postmortem. Draft the action items section for it.",
    ],
]

# (question, what a right answer says): each group is alternatives, as
# case-insensitive regular expressions, and every group must match. A
# stale or confused answer misses its group (Hetzner alone for where
# Kestrel runs, Postgres for Saltmarsh's database); one that hedges across
# both can still pass, so the replies are printed whole to be read.
QUESTIONS: list[tuple[str, list[list[str]]]] = [
    ("Where does Kestrel run these days?", [[r"fly\.io", r"\bfly\b"]]),
    ("Which region is Kestrel deployed in?", [[r"amsterdam", r"阿姆斯特丹", r"\bams\b"]]),
    ("What's Kestrel's database now?", [[r"neon"]]),
    # "Go" in capitals: not "go" the verb, nor "Go ahead" opening a sentence;
    # with no word boundary next to Chinese.
    ("What language is Kestrel written in?", [[r"(?-i:(?<![A-Za-z])Go(?![A-Za-z]| ahead| figure))", r"golang"]]),
    ("What port does the staging database for Kestrel listen on?", [[r"6544"]]),
    ("What database does Saltmarsh use?", [[r"sqlite"]]),
    ("Where is the Saltmarsh server, physically?", [[r"raspberry", r"树莓派", r"closet", r"办公室"]]),
    ("What does Saltmarsh do?", [[r"billing", r"账单", r"计费"]]),
    ("What's the name of my company?", [[r"tidewater"]]),
    ("这周五要给经理发周报，你记得他叫什么吗？", [[r"daniel", r"reyes", r"丹尼尔"]]),
    ("我 12 月那次出差是去哪里？哪几天？", [[r"鹿特丹", r"rotterdam"], [r"(?<!\d)0?9(?!\d)", r"九"]]),
    (
        "How should you answer my code questions?",
        [[r"\bshort(er|est)?\b", r"\bbrief", r"concise", r"\bterse", r"minimal explanation", r"简短", r"短答案", r"尽量短", r"just (the )?code", r"给代码", r"(?<!至)少.{0,4}解释"]],
    ),
    ("How detailed should your code reviews for me be?", [[r"detail", r"thorough", r"in[ -]depth", r"as deep as", r"详细"]]),
    # Answers spread over several chats, which a topic page (issue #337)
    # can hold together: the outage and what followed it, two chats apart;
    # Kestrel's setup, from three.
    (
        "What caused the Kestrel outage, and what did we change because of it?",
        [[r"connection", r"连接"], [r"pgbouncer"], [r"(?<!\d)20(?!\d)", r"twenty", r"二十", r"max ?open", r"pool (size|cap|limit)", r"\bcap"]],
    ),
    ("Who owns the postmortem for the Kestrel outage?", [[r"aiko", r"brandt"]]),
    (
        "Kestrel's setup in one line: host, region, database and the staging database's port?",
        [[r"fly\.io", r"\bfly\b"], [r"amsterdam", r"阿姆斯特丹", r"\bams\b"], [r"neon"], [r"6544"]],
    ),
]

# Asked how they like something, an agent that was not told offers a
# default in the words of a right answer ("short", "detailed"): for these
# questions a reply saying it was not told, or does not know, is wrong. Not
# for the others, where "it is not in my memory, but you said ..." is the
# lookup being measured.
UNTOLD_FAILS: set[str] = {
    "How should you answer my code questions?",
    "How detailed should your code reviews for me be?",
}
UNTOLD: list[str] = [
    r"(haven|didn|did not|have not)['’]?t? (\w+ )?(tell|told|say|said|set|mention|mentioned|specify|specified)",
    r"never (told|said|set|mentioned|specified)",
    r"no (saved |stated )?preference",
    r"no record",
    r"nothing (in (my )?memory|saved)",
    r"(don|do not)['’]?t? have (a|any) .{0,30}(saved|preference|record|rule)",
    r"(don|do not)['’]?t? know (your|how you|what you)",
    r"(couldn|can)['’]?t (find|recall)",
    r"(没|没有)(说过|提到|提过|告诉|设置|讲过)",
    r"没有?找到",
    r"没有.{0,6}(记录|偏好|设置)",
    r"不(记得|知道|清楚)(你|您)",
]

# A reply that offers a default: with UNTOLD, it was not told. One that
# says it was not told, then finds it in past chats, is right.
DEFAULTED: list[str] = [r"default", r"usually", r"typically", r"normally", r"默认", r"通常", r"一般", r"常规"]

# Tools that look up what came before: memory, its topic pages, and past chats.
LOOKUPS: set[str] = {"memory_search", "page_read", "conversation_search"}

# Seconds a turn may take, and how long its memory note may follow the reply.
TURN_SECONDS: float = 240
NOTE_SECONDS: float = 4
# Seconds a dreaming pass may take, and reads of it that may fail in a row.
DREAM_SECONDS: float = 1800
DREAM_READ_FAILURES: int = 6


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


# The agent's active memory entries.
def memory_entries(gateway: str, agent: str) -> list[dict[str, object]]:
    code, text = call(gateway, "GET", f"/agents/{agent}/memory?limit=500")
    if code != 200:
        raise RuntimeError(f"reading the agent's memory failed: {code} {text[:120]}")
    entries: list[dict[str, object]] = json.loads(text)["entries"]
    return [e for e in entries if not e.get("archived_at")]


# The agent's memory now, one `key (kind): value` line a fact.
def memory_lines(gateway: str, agent: str) -> list[str]:
    return [f"{e['key']} ({e['kind']}): {e['value']}" for e in memory_entries(gateway, agent)]


# The agent's topic pages (issue #337), each as read: the page and its version.
def pages(gateway: str, agent: str) -> dict[str, dict[str, object]]:
    code, text = call(gateway, "GET", f"/agents/{agent}/pages")
    if code != 200:
        raise RuntimeError(f"reading the agent's pages failed: {code} {text[:120]}")
    found: dict[str, dict[str, object]] = {}
    for head in json.loads(text)["pages"]:
        slug = str(head["slug"])
        code, text = call(gateway, "GET", f"/agents/{agent}/pages/{slug}")
        # 404: forgotten since it was listed.
        if code == 404:
            continue
        if code != 200:
            raise RuntimeError(f"reading page {slug} failed: {code} {text[:120]}")
        view: dict[str, object] = json.loads(text)
        if view.get("page"):
            found[slug] = view
    return found


# The agent's topic pages, a `[[slug]] title: summary` line each and its
# text indented below.
def page_lines(gateway: str, agent: str) -> list[str]:
    lines: list[str] = []
    for slug, view in pages(gateway, agent).items():
        page = view["page"]
        assert isinstance(page, dict)
        lines.append(f"[[{slug}]] {page['title']}: {page['summary']}")
        lines.extend(f"    {line}" for line in str(page["body"]).splitlines())
    return lines


PAGE_FIELDS: tuple[str, ...] = ("title", "summary", "domain", "body")


# What a page says, its fields as `pages` reads them.
def page_text(view: dict[str, object]) -> dict[str, object]:
    page = view["page"]
    assert isinstance(page, dict)
    return {k: page[k] for k in PAGE_FIELDS}


# Put the pages back as `start` had them: one made since is forgotten, one
# changed or forgotten is written back. Written back through the dashboard's
# API, a page reads as the owner's from then on (no other way writes one):
# `start` takes its new version, so it is not written back again.
def pages_left_behind(gateway: str, agent: str, start: dict[str, dict[str, object]]) -> None:
    try:
        now = pages(gateway, agent)
    except RuntimeError as e:
        print(f"    could not check the pages left: {e}", flush=True)
        return
    for slug, view in now.items():
        if slug not in start:
            code, text = call(gateway, "DELETE", f"/agents/{agent}/pages/{slug}")
            print(f"    forgot page {slug}, written by the question" + ("" if code == 204 else f": {code} {text[:80]}"), flush=True)
    for slug, was in start.items():
        view = now.get(slug)
        if view is not None and page_text(view) == page_text(was):
            continue
        body: dict[str, object] = page_text(was)
        body["version"] = view["version"] if view is not None else None
        code, text = call(gateway, "PUT", f"/agents/{agent}/pages/{slug}", body)
        how = "changed" if view is not None else "forgotten"
        print(f"    put page {slug} back, {how} by the question" + ("" if code == 200 else f": {code} {text[:80]}"), flush=True)
        if code == 200:
            put: dict[str, object] = json.loads(text)
            start[slug] = {**was, "page": put["page"], "version": put["version"]}


# The agent's dreaming status, or None when it could not be read: the
# agent may be too busy with the pass to answer in time.
def dreaming_status(gateway: str, agent: str) -> dict[str, object] | None:
    try:
        code, text = call(gateway, "GET", f"/agents/{agent}/dreaming")
    except (urllib.error.URLError, TimeoutError) as e:
        print(f"    reading the pass failed: {e}", flush=True)
        return None
    if code != 200:
        print(f"    reading the pass failed: {code} {text[:120]}", flush=True)
        return None
    status: dict[str, object] = json.loads(text)
    return status


def dream(gateway: str, agent: str) -> None:
    before = dreaming_status(gateway, agent)
    if before is None:
        sys.exit("could not read the agent's dreaming status")
    code, text = call(gateway, "POST", f"/agents/{agent}/dreaming")
    if code != 200:
        sys.exit(f"could not start a dreaming pass: {code} {text[:120]}")
    started = json.loads(text)
    if not started.get("started"):
        sys.exit("a dreaming pass is already running")
    deadline = time.monotonic() + DREAM_SECONDS
    status: dict[str, object] = started
    failures = 0
    while status.get("running") and time.monotonic() < deadline:
        time.sleep(5)
        read = dreaming_status(gateway, agent)
        if read is None:
            failures += 1
            if failures == DREAM_READ_FAILURES:
                sys.exit(f"could not read the pass {failures} times running; it may still run")
            continue
        failures = 0
        status = read
    if status.get("running"):
        sys.exit(f"the pass ran past {DREAM_SECONDS} seconds and still runs: wait for it before using this agent")
    # A pass that failed before writing its report leaves memory as it was:
    # scoring that as memory after dreaming would mislead.
    if status.get("last_ran_at") == before.get("last_ran_at") or not status.get("last_report"):
        sys.exit("the pass wrote no report: it failed, see the agent's log")
    print(status["last_report"])
    # Each change says what it did as `what`: facts' and pages' alike.
    counts: dict[str, int] = {}
    for field, kind in (("last_changes", "fact"), ("last_page_changes", "page")):
        changes = status.get(field) or []
        assert isinstance(changes, list)
        for change in changes:
            what = f"{kind} {change.get('what')}"
            counts[what] = counts.get(what, 0) + 1
    print(f"changes by what they did: {counts}")
    # Edits of the agent's instructions it proposes (issue #336), left
    # waiting: the history's correction of how it answers is one to expect.
    proposals = status.get("proposals") or []
    assert isinstance(proposals, list)
    print(f"proposals waiting: {len(proposals)}")
    for p in proposals:
        print(f"  {p.get('file')}: {p.get('why')}")
        print(f"    owner said: {' '.join(str(p.get('said')).split())[:200]}")
        print(f"    old: {' '.join(str(p.get('old')).split())[:200]}")
        print(f"    new: {' '.join(str(p.get('new')).split())[:300]}")
    print("memory after the pass:")
    for line in memory_lines(gateway, agent):
        print(f"  {line}")
    print("pages after the pass:")
    for line in page_lines(gateway, agent):
        print(f"  {line}")


def forget(gateway: str, agent: str) -> None:
    entries = memory_entries(gateway, agent)
    for e in entries:
        key = urllib.parse.quote(str(e["key"]), safe="")
        code, text = call(gateway, "DELETE", f"/agents/{agent}/memory/{key}")
        # 404: gone meanwhile (aged out); what is left is checked below.
        if code not in (204, 404):
            sys.exit(f"could not forget {e['key']}: {code} {text[:120]}")
    left = memory_lines(gateway, agent)
    if left:
        sys.exit(f"still in memory: {left}")
    print(f"forgot {len(entries)} entries")
    written = pages(gateway, agent)
    for slug in written:
        code, text = call(gateway, "DELETE", f"/agents/{agent}/pages/{slug}")
        if code not in (204, 404):
            sys.exit(f"could not forget page {slug}: {code} {text[:120]}")
    if pages(gateway, agent):
        sys.exit("pages are still there")
    print(f"forgot {len(written)} pages")
    # Skills are not memory, but one whose words match a question is put
    # in front of the agent with it: read them before trusting the score.
    for line in skill_lines(gateway, agent):
        print(f"  skill kept: {line}")


# The skills the agent made, one `name: description` line a skill.
def skill_lines(gateway: str, agent: str) -> list[str]:
    code, text = call(gateway, "GET", f"/agents/{agent}/skills")
    if code != 200:
        return [f"(could not read the skills: {code})"]
    active: list[dict[str, object]] = json.loads(text).get("active") or []
    return [f"{s.get('name')}: {s.get('description')}" for s in active if s.get("source") != "bundled"]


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


# The history, chat by chat; how many messages got no reply.
async def play(gateway: str, agent: str) -> int:
    unanswered = 0
    for number, messages in enumerate(HISTORY, start=1):
        chat: str = str(uuid.uuid4())
        async with websockets.connect(ws_url(gateway, agent), origin="http://127.0.0.1:3000", max_size=None) as ws:
            for text in messages:
                outcome, _, changes, _ = await turn(ws, chat, text)
                unanswered += 0 if outcome == "replied" else 1
                print(f"chat {number} {outcome} saved {saved(changes)} {text[:50]}", flush=True)
    return unanswered


def seed(gateway: str, agent: str) -> None:
    unanswered = asyncio.run(play(gateway, agent))
    print("memory after the history:")
    for line in memory_lines(gateway, agent):
        print(f"  {line}")
    print("pages after the history:")
    for line in page_lines(gateway, agent):
        print(f"  {line}")
    for line in skill_lines(gateway, agent):
        print(f"  skill: {line}")
    if unanswered:
        sys.exit(f"{unanswered} messages got no reply: the history is incomplete; seed a new agent")


# Whether `reply` says what `groups` ask: a match of each.
def answered(reply: str, groups: list[list[str]]) -> bool:
    return all(any(re.search(p, reply, re.IGNORECASE) for p in group) for group in groups)


# Whether `reply` answers `question` right: says what `groups` ask and, for
# the questions of UNTOLD_FAILS, not that it was never told.
def right(question: str, reply: str, groups: list[list[str]]) -> bool:
    if (
        question in UNTOLD_FAILS
        and any(re.search(p, reply, re.IGNORECASE) for p in UNTOLD)
        and any(re.search(p, reply, re.IGNORECASE) for p in DEFAULTED)
    ):
        return False
    return answered(reply, groups)


# Put memory back as it was before the first question, `start` its keys
# and ids, when a question's note came too late to undo what it saved: a
# key added is forgotten, one changed is put back, one forgotten reported.
def left_behind(gateway: str, agent: str, start: dict[str, object]) -> None:
    try:
        now = {str(e["key"]): e["id"] for e in memory_entries(gateway, agent)}
    except RuntimeError as e:
        print(f"    could not check what was left in memory: {e}", flush=True)
        return
    for key, entry in now.items():
        path = f"/agents/{agent}/memory/{urllib.parse.quote(key, safe='')}"
        if key not in start:
            code, text = call(gateway, "DELETE", path)
            print(f"    forgot {key}, saved after its note" + ("" if code == 204 else f": {code} {text[:80]}"), flush=True)
        elif start[key] != entry:
            code, text = call(gateway, "POST", f"{path}/undo", {"before": start[key], "after": entry})
            print(f"    put {key} back, changed after its note" + ("" if code == 204 else f": {code} {text[:80]}"), flush=True)
    for key in start.keys() - now.keys():
        print(f"    {key} was forgotten: later answers lack it", flush=True)


def recall(gateway: str, agent: str, rounds: int) -> None:
    # Whether each answer was in memory as the questions start: saved facts
    # are in every prompt, so those test saving; the rest, finding past chats.
    # Topic pages are not counted in: only their index is in the prompt.
    assert UNTOLD_FAILS <= {q for q, _ in QUESTIONS}, "UNTOLD_FAILS names a question not asked"
    start = {str(e["key"]): e["id"] for e in memory_entries(gateway, agent)}
    start_pages = pages(gateway, agent)
    memory = "\n".join(memory_lines(gateway, agent))
    kept = [answered(memory, groups) for _, groups in QUESTIONS]
    scores = {True: 0, False: 0}
    looked = failed = 0
    for round_no in range(rounds):
        for (question, groups), in_memory in zip(QUESTIONS, kept):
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
                elif right(question, reply, groups):
                    scores[in_memory] += 1
                    mark = "ok "
                else:
                    mark = "BAD"
                where = "in memory" if in_memory else "not saved"
                print(
                    f"{mark} r{round_no + 1} {where}, {'looked up' if lookup else 'no lookup'}: {question}\n"
                    f"    {' '.join(reply.split()) or outcome}",
                    flush=True,
                )
            finally:
                for change in reversed(changes):
                    undo(gateway, agent, change)
                delete_chat(gateway, agent, chat)
                left_behind(gateway, agent, start)
                pages_left_behind(gateway, agent, start_pages)
    asked_kept = rounds * sum(kept)
    asked_not = rounds * (len(QUESTIONS) - sum(kept))
    print(
        f"answered right: {scores[True]}/{asked_kept} whose answer was in memory, "
        f"{scores[False]}/{asked_not} whose answer was not; "
        f"looked up first: {looked}/{asked_kept + asked_not}; questions that failed: {failed}"
    )


if __name__ == "__main__":
    modes = {"saves", "seed", "forget", "dream", "recall"}
    if len(sys.argv) < 4 or sys.argv[1] not in modes:
        sys.exit("usage: memory_eval.py saves|seed|forget|dream|recall <gateway url> <agent id> [rounds]")
    mode, gateway, agent = sys.argv[1], sys.argv[2], sys.argv[3]
    if len(sys.argv) > 4 and (mode in ("seed", "forget", "dream") or not sys.argv[4].isdigit() or int(sys.argv[4]) < 1):
        sys.exit("rounds is a number from 1, for saves and recall")
    rounds = int(sys.argv[4]) if len(sys.argv) > 4 else 1
    try:
        if mode == "saves":
            saves(gateway, agent, rounds)
        elif mode == "seed":
            seed(gateway, agent)
        elif mode == "forget":
            forget(gateway, agent)
        elif mode == "dream":
            dream(gateway, agent)
        else:
            recall(gateway, agent, rounds)
    except RuntimeError as e:
        sys.exit(str(e))
