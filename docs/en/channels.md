# Chat channels

**English** | [简体中文](../zh/channels.md)

## Channel adapters

Lanting ships a stable HTTP + WebSocket protocol at `/api/v1/channel` for external adapter daemons. Adapters run outside Lanting's trust zone and translate between chat platforms and Lanting's wire format.

| Adapter | Repository | Status |
|---------|-----------|--------|
| Telegram | [lanting-channel-telegram](https://github.com/amplimit/lanting-channel-telegram) | Available |
| Lark / Feishu | [lanting-channel-lark](https://github.com/amplimit/lanting-channel-lark) | Available |
| Discord | [lanting-channel-discord](https://github.com/amplimit/lanting-channel-discord) | Available (gateway 0.2.11 or later) |
| Slack | — | Planned |

From v0.2.13, `sudo lanting update` updates the adapters on the machine after the gateway, each from its own latest release (see [Upgrading](install.md#upgrading)).

The Lark / Feishu adapter takes Lark's events over Lark's long connection, which needs no public URL, or on an HTTP webhook (`im.message.receive_v1`). It answers private chats, and groups and their threads (topics): a mention of the bot in a group, a reply to one of its messages or a command is to it, and a thread is a conversation of its own (see [Group chats](#group-chats)). See its README for setup, the permissions groups need, and the message kinds it carries.

The Discord adapter answers private messages and server channels: a mention of the bot in a channel, or a reply to one of its messages, opens a thread, a conversation of its own, and a server can be let in as a whole or a channel at a time (see [Group chats](#group-chats)). See its README for the bot's setup.

An agent can only send through the channel accounts that `[[bindings]]` binds to it. With an account's `dm_policy = "allowlist"` (the default) it can only message senders in `allow_from` or admitted with an invite code (below); with `dm_policy = "open"` it can message anyone the bot can reach on that platform, so use `open` only for bots meant to be public. With `dm_policy = "allowlist"`, it can message a group only while the group may use the bot (see [Group chats](#group-chats)); with `open`, any chat the bot can reach, groups included.

**Admitted or connected.** These are two different things, and the owner needs the second for their own account:

- *Admitted* (`allow_from`, an invite code, or anyone on an `open` account): the bot answers the sender. Lanting takes them for someone other than the agent's owner, whoever they are.
- *Connected* (linked to a Lanting account; see "Connecting a chat account"): the bot answers them as that Lanting user, and as the agent's owner when they own it.

An owner whose own chat-app account is only admitted is treated as someone else there: the agent's shell, file and memory tools wait for their approval, which they can give only in the web chat (see [Tools in other people's conversations](chats.md#tools-in-other-peoples-conversations)); nothing they say there changes the agent's memory; the admin commands (`/model`, ...) need `admins`, and even then the calls that wait for the owner (shell, files, memory, MCP) are approved only from the web chat; and those chats are not searched with their others nor listed in the web chat. So connect your own account from the agent's settings page (**chat apps** > **connect**), even when the bot already answers it: open the link shown, or send the bot `/start <code>` (a bare code connects only an account the bot does not answer yet; one it answers passes it on to the agent). It stays admitted as before. The **chat apps** section lists connected accounts only. `lanting access list` shows the senders let in by `allow_from` or an invite, with `linked="<name>"` beside those connected (an `open` account's senders are not listed).

## Chat commands

A message that is only a command is answered by the gateway or the agent and never reaches the model, in a channel conversation and in the dashboard chat (where typing `/` lists them). `/name@botname` works too; an unknown command, or a command given words it does not take, gets a short answer saying so.

| Command | Does |
|---------|------|
| `/new` (`/reset`, `/clear`) | starts a new chat; the earlier one is kept |
| `/stop` | stops the reply being written |
| `/retry` | answers the last message again |
| `/undo` | takes back the last message and its reply; they stay stored as a version |
| `/status` | the agent, the chat's model and thinking, its title and length, replies waiting |
| `/model [name\|number\|default]` | lists the models the agent may use, or sets this chat's own; `/new` goes back to the agent's |
| `/think [off\|on\|level\|tokens\|default]` | shows or sets how much this chat's model thinks, within what its `thinking` offers |
| `/agent_model [name\|number\|default]` | sets the agent's model, as its settings page does, for every chat without one of its own |
| `/usage [days]` | the agent's model calls and tokens, per model (30 days by default) |
| `/approve [always] [id]`, `/deny [id]` | answer the step of this conversation waiting for approval: the one named by its request id, else the one that waited longest |
| `/allow <sender>`, `/allow group <id>` | the agent's owner, in their connected chat with the bot, lets in someone, or a group, the bot turned away (see [Who can reach a bot](#who-can-reach-a-bot)) |
| `/disconnect` | in a chat app, ends this account's link to a Lanting account (see [Connecting a chat account](#connecting-a-chat-account)) |
| `/whoami` | who the gateway takes you for, and whether you may use the admin commands |
| `/help` (`/commands`) | lists them |

`/model`, `/think`, `/agent_model`, `/usage`, `/approve` and `/deny` spend the agent owner's credentials or let a step through, so only admins may use them: in the dashboard, the agent's owner; in a channel, the agent's owner once they connected that chat account to their Lanting account (see [Connecting a chat account](#connecting-a-chat-account)), and the senders listed in the account's `admins` (none by default):

```toml
[[channels.telegram.accounts]]
id = "acme-bot"
allow_from = ["tg:123456789", "tg:987654321"]
admins = ["tg:123456789"]
```

In a chat app whose adapter shows buttons (Telegram, Discord), the message saying a step waits for approval carries **Approve**, **Approve for this chat** and **Deny** when the person in that chat may decide: a press sends `/approve <id>`, `/approve always <id>` or `/deny <id>` for that request, as if typed, with the same checks; the bot takes the buttons off the message once one is pressed. A request decided meanwhile (in the web chat, or by another press) answers that it was already decided. Adapters without buttons show the text, which says how to answer by command.

A Telegram adapter that knows the command list sets it as the bot's command menu (`setMyCommands`) when it connects, so typing `/` in Telegram shows them. The Discord adapter sets them as the bot's slash commands, with a `text` option for those that take something after their name.

## Invite codes

Instead of adding every team member to `allow_from` and restarting the gateway, an operator can hand out one-time invite codes for an `allowlist` account:

```sh
lanting invite create --channel telegram --account acme-bot           # expires in 24h
lanting invite create --channel telegram --account acme-bot --expires 2h
```

The command prints a code such as `7K3M-QX9P-2HWD-RT4B` once. Send it to the person over a channel you trust (the way you hand out the code is what vouches for them). They message the code to the bot in a private chat, or open `https://t.me/<bot>?start=<code>`, which sends `/start <code>`; case, dashes and spaces don't matter. The gateway then adds their sender id to the account's allowlist, marks the code used, records a `channel_access.granted` audit entry and replies with a short welcome. The code itself is not passed to the agent. Their later messages reach the agent like those of anyone in `allow_from`.

- A code works once, only for the channel and account it was created for, and expires after `--expires` (default 24h, at most 30d). Lanting stores only its SHA-256 hash.
- A wrong, used, expired or revoked code gets the same answer ("That pairing code is not valid or has expired."), so a sender can't tell which. Each sender gets 5 attempts per account every 15 minutes; after that any code, a valid one too, is answered "Too many tries" until the 15 minutes are over. Failed attempts are logged.
- On `dm_policy = "open"` accounts everyone is already admitted, so codes are passed to the agent as ordinary messages.
- An invite code admits a sender; it does not connect them to a Lanting account. For the operator's or an agent owner's own chat-app account, use **chat apps** > **connect** instead (see "Connecting a chat account"), or as well, if it is already admitted.

A sender who is not paired yet is answered and never reaches the agent: `/start` gets a welcome that asks for the pairing code, `/help` explains how to pair, and any other message "Not paired yet. Send your pairing code, or /help." Every message is answered, at most 3 a minute per sender (and to at most 10,000 senders at once per account), so a stranger cannot make the bot send more. Commands are read in any case, with or without `@botname`. The texts can be set per account, for a bot that speaks another language; a text left out or blank keeps the default, and changes apply without a restart:

```toml
[channel_texts.telegram.acme-bot]
welcome      = "你好！使用前请先配对：发送你拿到的配对码。"
unpaired     = "还没有配对。请发送配对码，或发送 /help。"
invalid_code = "配对码无效或已过期。"
help         = "这个机器人只回复已配对的人。请发送管理员给你的配对码。"
paired       = "配对成功，现在可以聊天了。"
too_many_tries = "尝试次数太多，请几分钟后再发送配对码。"
```

A text is cut to 2000 characters, and the gateway warns about texts for an account it does not declare.

The agent's owner can do the same from its settings page (see [Who can reach a bot](#who-can-reach-a-bot)). The operator manages invites and admitted senders with the same direct-database commands as `lanting user` (no gateway restart needed):

```sh
lanting invite list [--channel telegram] [--account acme-bot]   # status of each invite; codes are never shown again
lanting invite revoke <invite-id>                               # an unused invite
lanting access list [--channel telegram] [--account acme-bot]   # allow_from entries and invited senders
lanting access revoke --channel telegram --account acme-bot tg:123456789
lanting access revoke --all --account acme-bot [--channel telegram]   # every invited sender of the account
```

`access revoke` applies to the sender's next message, and the agent can no longer message them either. Entries in `allow_from` can only be removed from the config file; `access revoke` warns when a sender it removed is still listed there.

Invited senders are stored per account and outlive config edits. If an account is removed or switched to `open`, its grants stop applying but are kept, and apply again if the account comes back as `allowlist`. The gateway warns about such grants at start-up and `access list` marks them; clear them with `lanting access revoke --all`.

## Group chats

A bot can be used in the groups of its platform (Telegram groups and supergroups, not broadcast channels; Discord servers' channels and their threads; Lark groups and their threads), set per account:

```toml
[[channels.telegram.accounts]]
id = "acme-bot"
group_policy = "allowlist"           # "off" (the default), "allowlist" or "open"
allow_groups = ["tg:-1001234567890"] # with "allowlist"
```

- `off`: group messages are not used. A group that addresses the bot is told the bot is not used in groups yet, is listed for the owner as turned away, and the owner is told in their connected chat that groups are off for the bot and where to turn them on (no button, as letting the group in would do nothing yet).
- `allowlist`: the groups in `allow_groups`, and those the agent's owner lets in (see "Who can reach a bot"), may use it. A group not let in that addresses the bot is told it is not let in yet, is listed for the owner as turned away, and the owner is told in their connected chat with an **Allow the group** button (`/allow group <id>`). Talk in such a group that does not address the bot is not kept.
- `open`: every group the bot is added to. The agent can send to a group it was used in while the account is `open`.

A group let in lets its members use the bot there, and only there: it does not admit them to private chats.

**One conversation per group.** Everyone in a group shares one conversation with its own chats (`/new` starts another for all of them; `/retry` works in private chats only, since the last message may be someone else's). The reply goes to the group as a reply to the message it answers. Each message the agent gets says who wrote it: the name the platform shows (in quotes) and their sender id, and "your owner" when it is the agent's owner's connected account. Lines that members write that read like one of these labels are quoted.

**Servers and threads.** A platform whose groups are part of a larger one (Discord: a channel of a server) says so, and the server can be let in as a whole: the owner's notice of a channel turned away offers **Allow the whole server** and **Allow this channel**, and `allow_groups` and `/allow group` take either id. A channel may use the bot while it or its server is let in; letting in a server lets in all of it, channels made later included, for everyone in it. A thread in a channel is a conversation of its own, with its own chats, and replies go to it; the answer to a channel not let in goes to the channel, unless the thread was let in before. The agent may send only to channels and threads it has seen, while they or their server may use the bot; a server is not a place to send to (the gateway refuses one it knows, and an adapter refuses any). The agent is told the server, channel and thread a message was written in.

**When it answers.** The agent answers a message that addresses the bot: one that names it (`@acme_bot`), replies to one of its messages, or is a command. Other messages are not answered. The gateway keeps the last 30 of them per group (500 characters each, in memory only) and gives them to the agent with the next message that addresses it, as what was said since it was last addressed.

**Telegram's privacy mode.** It is on by default, and it is fixed for each group when the bot is added to it. While it is, Telegram gives the bot in a group only service messages (members joining and leaving, pins, a new title), commands meant for it (`/help@acme_bot`, or `/help` when it was the last bot to write there), replies to its messages and to messages meant for it, and messages sent via it: a mention that is not a reply never reaches it. Turn it off with BotFather (`/setprivacy`, Disable), then remove the bot from each group and add it again, as only that applies the change to a group; a group already let in stays let in. A bot that is an administrator of the group sees every message either way. The adapter says, for each group, whether the bot sees every message there, where it knows: from the mode the bot had when it was added, from its being an administrator there, or from a message only such a bot gets. Where it does not, or the gateway does not know (as after a restart, until the group writes again), the group's welcome asks members to reply to the bot or send it a command such as `/help@acme_bot`, and names a mention only where it is known to reach the bot. Where it is known not to, the owner who lets the group in is told how to turn privacy mode off, and the agent's settings page marks the group among those let in (not those in `allow_groups`, which it lists as ids).

**What reaches the bot.** An adapter may say which messages to the bot reach it in a group: a mention of it, a reply to one of its messages, or a command. A Lark bot without the permission to read every group message gets only the messages that mention it. The group's welcome then names only those. The owner who lets the group in is told that only those reach the bot, and that its adapter's README says how to let it see every message. Where the adapter does not say, as the Telegram and Discord adapters do not, the texts are as above.

**Who is who.** Whether a message is the owner's is decided per message. What the agent says in a group the whole group reads, and other members' lines come into the owner's turn too, so the owner's connected account there is not treated as in a private chat. Their turn is given none of what memory holds privately: no private facts, no recent events, and no prompt to save what they say unasked (the public facts it has, as every chat does); what they ask the agent to save is saved private, with no suggestion to make it public, though a fact it only repeats keeps its visibility. The tools in the table under [Tools in other people's conversations](chats.md#tools-in-other-peoples-conversations) wait for them as for anyone there, asked in their own chat with the same bot and in the web chat, and the request says they asked in the group, where always allowing it allows it for everyone there (for a tool that runs things, that exact call only); what they ask the agent to save or forget is done without asking. What the reading tools and subagents gave is not kept in a reply's steps for later turns, and the group's summaries never save facts to memory. Everyone else is someone other than the owner (see [Tools in other people's conversations](chats.md#tools-in-other-peoples-conversations)): their calls wait for the owner, who is asked in their own chat with the same bot and in the web chat, never in the group; the group is told the agent is checking with its owner, and the owner is shown what that member wrote. "Always allow there" applies to the group. In the group itself, `/approve` and `/deny` need the step's id, so the owner decides only a step they saw. A group's chats are not the owner's own: they are not searched with the owner's chats, and a task scheduled there is not the owner's.

<a id="who-can-reach-a-bot"></a>
## Who can reach a bot

An agent's settings page manages its bots without the CLI (**who can reach the bot**, owner only; `GET /agents/{id}/channel-access`). For each account bound to the agent, it sets who may write to it in private chats (`dm_policy`: those let in, or anyone) and in groups (`group_policy`: off, those let in, or any group it is added to). A change is written to the account's `[[channels.<channel>.accounts]]` table in config.toml, keeping the rest of the file (comments included), and applies at once, without a restart (`PUT .../channel-access/policy`, audited as `channel_account.policy.changed` with what it was). What it writes must load: if config.toml holds the account otherwise (an inline table), or has a hand edit the gateway could not load, the file is left as it is, nothing changes, and the page says why. Opening a bot to anyone asks first. With `trust_header` on, only config.toml sets them. Turning groups on lets the owner be told again of the groups turned away while they were off; a group cannot be let in while they are off. It lists:

- the senders in `allow_from` (changed in config.toml only);
- the senders let in by an invite or connect code, or by the owner, and whether each is connected to a Lanting account (the owner's own is marked). **remove** takes their access back from their next message (`DELETE .../channel-access/senders`); the owner's own connected account stays let in while it is connected.
- the invite codes made for it. **make an invite code** (1 hour to 30 days) shows a code once, with a `t.me` link when the bot's username is known; an unused one can be revoked. Connect codes are their users' own and are not listed.
- the groups it may be used in: those in `allow_groups`, those let in by the owner (**remove**), and with `open` those it was used in (while groups are `off`, none is used, but those let in stay for when they are on). A server let in as a whole is marked as one, and a channel let in names its server and, a server's channel, is named as its adapter last called it, renamed since or not, whichever of it and its server was let in first;
- the senders and groups it turned away recently, a group by its title and a server's channel with its server, which **let in the whole server** lets in with every channel in it: who, about how many times (counted as often as they are answered, at most 3 a minute), when last, and the start of what they last said, with anything that reads as a pairing code left out. **let in** admits them (`POST .../channel-access/senders`), and **dismiss** forgets them. Each account keeps the 100 who wrote last, for 30 days. Someone let in otherwise (`allow_from`, a code, the owner's connected account) who sends a code that does not work is not listed.

A sender can also be let in by id.

When someone the bot turns away writes, and the agent's owner connected their own account on that channel, the owner is told in their chat with the same bot (Telegram delivers it only if they have started that bot): who wrote and what, as plain text, with an **Allow** button that sends `/allow <sender>`. They are told once a day per sender, and about at most 5 senders an hour per account. The setting on the same page turns this off (`config.notify_unpaired = false`). Only the agent's owner can use `/allow`; it lets the sender in to the bot the owner sends it to. It lets in only an id that bot has seen, turned away or let in: a group's or a server's as a group, with or without the word `group`, and a sender's as a sender (`/allow group` with a sender's id is refused). An id it has not seen is answered so, and nothing is let in; the turned away are kept for 30 days after they last wrote (the last 100 per bot), so for an older notice, have them write to the bot again.

A sender let in is told they can talk now. Letting in, removing and making or revoking a code are audited as `channel_access.granted` (with `"by": "owner"`), `channel_access.revoked`, `channel_invite.created` and `channel_invite.revoked`.

<a id="connecting-a-chat-account"></a>
## Connecting a chat account

A Lanting user can connect their own Telegram account (or another chat app's) to their Lanting account, without the operator. An agent's owner should connect the account they talk to its bot from: until then, the bot answers it as someone else's (see "Admitted or connected"). On an agent's settings page, **chat apps** > **connect** makes a pairing code for each channel account the agent is bound to; it works once, for 10 minutes. The person sends it to the bot, or opens the link shown beside it, which sends `/start <code>`. The gateway then admits the sender as an invite does, links the sender to the Lanting user who made the code, and replies "Connected to Lanting account <name>."

- A linked sender who owns the agent may use the admin commands (`/model`, `/approve`, ...) without being listed in `admins`; `admins` stays for people without a Lanting account.
- A linked sender may write to the bots of every agent of the same user without another code.
- A sender is one user's, and a user has one sender per channel: linking again replaces the earlier link, and the earlier sender loses what the user's codes gave it. A code for a sender linked to another user is refused ("already connected to another Lanting account"): the person sends `/disconnect` to the bot first, which ends the link whoever it is to (`lanting access unlink --channel telegram tg:123` does the same for the operator). A sender who can already write to the bot links with the link (`/start <code>`) too; a plain invite code sent that way is left for its person.
- Links are listed, and removed, under **chat apps** on any agent's settings page (`GET` and `DELETE /me/channel-links`). Disconnecting takes back the access the user's codes gave the sender; an admission they had otherwise (`allow_from`, an invite) stays.
- An account bound to several agents (`[[bindings]]`) sends its messages to the first; only that agent's owner can make codes for it.
- Links are per channel, so an adapter's sender ids must be the same person on every account of the channel, as Telegram's user ids are. On Lark a sender is its `union_id`, the same person in every custom app of the tenant (an earlier Lark adapter gave the per-app `open_id`). Each message names the id its sender went by before, and the gateway notes it for the account (audited as `channel_sender.alias_noted`) and keeps what it had under the old id: the old id's admission counts for the new one, both ways (the agent may write to either), so the old id's chats, scheduled tasks and replies on their way still reach the person; an old id in `allow_from` or `admins` still matches, and the gateway's log says to replace it. Only the link moves to the new id, as a user has one sender per channel, and only when the account the message came through knows the old id (it admitted or turned it away, or a code was used by it there): an account cannot take the link of another account's sender. An account keeps at most 4 earlier ids per sender, the newest and the one whose link moved. The account's adapter is trusted here: one whose token leaks could name such an id as an earlier id of an id it chooses, which would then be that person on every account of the channel (see [Security Model](security.md#security-model)). A link the new id has already stays, and the old one's goes. Either is audited as `channel_link.moved`, with the users of both when one was dropped. Once the link moved, the old id's chats are listed under **in chat apps** with the new id's. A gateway before 0.2.17 does not take the new ids, and the adapter sends it the old ones. Going back: an adapter that gives the old ids again finds their admissions and chats where they were, but a link that moved is under the new id, so connect again; a gateway before 0.2.17 cannot open the database this one migrated, so going back to one means the backup taken before the update (`lanting restore`), which has no new ids, while an adapter that keeps giving them (the Lark adapter does, once a gateway took them) comes to it with senders it does not know: its README says how to give the old ids again. `lanting access list` shows who each sender is linked to. Creating a code and linking and unlinking are audited as `channel_link.code_created`, `channel_link.created` and `channel_link.removed`.
- Codes made with `lanting invite create` keep working as before: they admit a sender and link them to no one.

**Chat-app chats in the web chat.** Once connected, a user's chats with an agent in that chat app are listed in the agent's web chat too, under **in chat apps**, marked with the app (`GET /agents/{id}/channel-chats`); only their own, never other people's chats with the agent. One opens read-only: its messages, and the versions `/retry` and `/undo` left, which can be switched as in a web chat. In place of the message box a line says the chat lives in the app and continues there, with **continue on the web** (`POST /agents/{id}/chats/{chat}/move`). That moves it for good: it becomes one of the user's web chats, the app's next message starts a new chat if it was the app's current one, scheduled tasks made in it deliver to the web chat from then on, and the bot says in the app that the chat moved. It is refused while a reply runs or waits in the chat, and happens in order with the app's messages, so none lands in the chat once it moved. The bot names an earlier chat that moved, so it is not taken for the current one. Moves are audited as `chat.moved_to_web`. The files an agent sent are listed and downloaded only for the user's own chats, web or linked, not the ones it sent other people in a chat app.

The link needs the bot's username on the account; without it the page shows only the code:

```toml
[[channels.telegram.accounts]]
id           = "acme-bot"
bot_username = "acme_bot"    # the Telegram bot's username, for https://t.me/acme_bot?start=<code>
```

The reply to a link can be set like the other texts, with `{name}` for the account's name: `linked = "已连接到 Lanting 账号 {name}。"` under `[channel_texts.<channel>.<account>]`.
