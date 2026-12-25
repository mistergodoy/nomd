// Written by `nomd init --harness opencode`: run it again to update it, do not edit it.
//
// nomd's hooks and MCP server for OpenCode 2. Each hook runs
// `nomd hook --harness opencode <event>` with Claude Code's input on stdin.
// Nothing here may throw: OpenCode takes a session hook that fails as a
// defect, which stops the user's message or the agent's step.
import { spawn } from "node:child_process"

// Whether a rule has a shell command trigger: only then does nomd run before
// each shell command.
const SHELL_RULES = false

// Longer than nomd's own limits (its judge answers within them).
const TIMEOUT_MS = 30_000

// The session of a harness that started this OpenCode, which the agent's
// commands would take for their own.
const INHERITED = ["NOMD_SESSION_ID", "CLAUDE_CODE_SESSION_ID", "KIMI_CODE_SESSION_ID", "CODEX_SESSION_ID"]

// Runs one of nomd's hooks: its output, or why it failed, which also goes to
// OpenCode's log. Never rejects.
async function run(event, input) {
  const result = await execute(event, input)
  if (result.error) console.error(`nomd: ${event}: ${result.error}`)
  return result
}

function execute(event, input) {
  return new Promise((resolve) => {
    let done = false
    let timer
    const end = (result) => {
      if (done) return
      done = true
      clearTimeout(timer)
      resolve(result)
    }
    try {
      const child = spawn("nomd", ["hook", "--harness", "opencode", event], {
        cwd: input.cwd,
        stdio: ["pipe", "pipe", "pipe"],
        windowsHide: true,
      })
      const out = []
      const err = []
      timer = setTimeout(() => {
        child.kill()
        end({ error: `nomd hook ${event} took more than ${TIMEOUT_MS / 1000} s` })
      }, TIMEOUT_MS)
      child.stdout.on("data", (chunk) => out.push(chunk))
      child.stderr.on("data", (chunk) => err.push(chunk))
      child.on("error", (e) => end({ error: `nomd did not run: ${e.message}` }))
      child.stdin.on("error", () => {})
      child.on("close", (code) => {
        if (code !== 0) {
          const why = Buffer.concat(err).toString("utf8").trim()
          return end({ error: why || `nomd hook ${event} ended with code ${code}` })
        }
        const text = Buffer.concat(out).toString("utf8").trim()
        if (!text) return end({ output: {} })
        try {
          end({ output: JSON.parse(text) })
        } catch {
          end({ error: `nomd hook ${event} answered what is not JSON` })
        }
      })
      child.stdin.end(JSON.stringify(input))
    } catch (e) {
      end({ error: `nomd did not run: ${e}` })
    }
  })
}

export default {
  id: "nomd",
  async setup(ctx) {
    // A remote workspace: its files and its database are not on this machine.
    if (ctx.location.workspaceID) return

    // Sessions whose start this instance gave: their hooks' input.
    const known = new Map()
    // Context waiting for the session's next step.
    const pending = new Map()
    // Starts under way: whoever needs the session meanwhile waits for it.
    const starting = new Map()
    // Starts that failed, with their source: tried again at the next message.
    const failed = new Map()
    // Sessions whose conversation may have been compacted since looked at.
    const suspect = new Set()
    // The compaction each session's conversation begins with, as last seen.
    const seen = new Map()
    // Sessions forked here, with no start of their own yet.
    const forked = new Set()
    // Sessions already asked for their handoff in this turn.
    const asked = new Set()
    // Sessions with a turn under way.
    const working = new Set()

    const push = (sessionID, message) => {
      const list = pending.get(sessionID) ?? []
      list.push(message)
      pending.set(sessionID, list)
    }

    // Runs a hook of a session, its context left for the next step.
    const hook = async (event, sessionID, input) => {
      const result = await run(event, input)
      const text = result.output?.hookSpecificOutput?.additionalContext
      if (text) push(sessionID, { text })
      return result
    }

    // The session's place: a subagent is a session of its own in OpenCode,
    // whose hooks run in the one that started it all, under its id.
    const place = async (sessionID) => {
      const info = await ctx.session.get({ sessionID })
      let root = info
      while (root.parentID) root = await ctx.session.get({ sessionID: root.parentID })
      const cwd = info.location?.directory ?? ctx.location.directory
      if (root === info) return { session_id: sessionID, cwd }
      return { session_id: root.id, cwd, agent_id: sessionID, agent_type: info.agent ?? "subagent" }
    }

    // The compaction a conversation begins with, if it was ever compacted:
    // OpenCode gives it from the last one on.
    const compactionOf = ([first]) =>
      first?.type === "compaction" && first.status === "completed" ? first.id : undefined

    // Whether the session was compacted since its start was last given. Read
    // from the conversation: the event of its end can come after the step.
    const compacted = async (sessionID) => {
      if (!suspect.has(sessionID)) return false
      let messages
      try {
        messages = await ctx.session.context({ sessionID })
      } catch (e) {
        // The message still goes with its memory: looked at again in the step.
        console.error(`nomd: compaction: ${e}`)
        return false
      }
      const id = compactionOf(messages)
      // Still being written, or failed: looked at again in the next step.
      if (!id || id === seen.get(sessionID)) return false
      suspect.delete(sessionID)
      seen.set(sessionID, id)
      return true
    }

    // Opens the session for nomd, once, and again after a compaction or a
    // start that failed.
    const begin = (sessionID) => {
      const running = starting.get(sessionID)
      if (running) return running
      const start = open(sessionID).finally(() => starting.delete(sessionID))
      starting.set(sessionID, start)
      return start
    }

    const open = async (sessionID) => {
      const before = known.get(sessionID)
      let source = before && ((await compacted(sessionID)) ? "compact" : failed.get(sessionID))
      if (before && !source) return before
      const input = before ?? (await place(sessionID))
      // A subagent's start goes into its parent's session, open by then.
      if (input.agent_id) await begin(input.session_id)
      if (!source) {
        const messages = await ctx.session.context({ sessionID })
        seen.set(sessionID, compactionOf(messages))
        if (forked.delete(sessionID)) source = "fork"
        else source = messages.length > 0 ? "resume" : "startup"
      }
      known.set(sessionID, input)
      const result = input.agent_id
        ? await hook("subagent-start", sessionID, input)
        : await hook("session-start", sessionID, { ...input, source })
      if (result.error) failed.set(sessionID, source)
      else failed.delete(sessionID)
      return input
    }

    // Ends a session, or a subagent, for nomd.
    const finish = async (sessionID) => {
      const input = known.get(sessionID)
      known.delete(sessionID)
      for (const kept of [pending, failed, suspect, seen, forked, asked, working]) kept.delete(sessionID)
      if (input) await run(input.agent_id ? "subagent-stop" : "session-end", input)
    }

    // A callback of OpenCode's that never throws.
    const safely = (what, callback) => async (event) => {
      try {
        await callback(event)
      } catch (e) {
        console.error(`nomd: ${what}: ${e}`)
      }
    }

    // OpenCode has no way to refuse a message: the failure goes with it.
    const warn = (sessionID, error) =>
      push(sessionID, {
        text: `nomd: this message goes without the project's memory. Tell the user, and do not take the memory for empty: ${error}`,
        description: "nomd failed on this message",
      })

    await safely("registering the MCP server", () =>
      ctx.mcp.transform((editor) => {
        // One the user configured under this name stays.
        if (editor.get("nomd")) return
        editor.set("nomd", { type: "local", command: ["nomd", "mcp", "--harness", "opencode"], codemode: false })
      }),
    )()

    await ctx.session.hook(
      "fork",
      safely("fork", (event) => {
        forked.add(event.sessionID)
      }),
    )

    await ctx.session.hook(
      "prompt",
      safely("prompt", async (event) => {
        working.add(event.sessionID)
        asked.delete(event.sessionID)
        let input
        try {
          input = await begin(event.sessionID)
        } catch (e) {
          warn(event.sessionID, e)
          throw e
        }
        // What a subagent is asked is the agent's text, not the user's.
        if (input.agent_id) return
        const result = await hook("prompt", event.sessionID, { ...input, prompt: event.prompt?.text ?? "" })
        if (result.error) warn(event.sessionID, result.error)
      }),
    )

    // Before a summary is written, also one written ahead in the background.
    await ctx.session.hook(
      "compaction",
      safely("compaction", (event) => {
        if (known.has(event.sessionID)) suspect.add(event.sessionID)
      }),
    )

    await ctx.session.hook(
      "experimental.step",
      safely("step", async (event) => {
        if (suspect.has(event.sessionID)) await safely("compaction", begin)(event.sessionID)
        const messages = pending.get(event.sessionID)
        pending.delete(event.sessionID)
        if (messages) event.messages.push(...messages)
      }),
    )

    await ctx.session.hook(
      "experimental.idle",
      safely("idle", async (event) => {
        const { sessionID } = event
        const input = known.get(sessionID)
        if (!input) return
        // Its subagents (or images, videos) still run, and their end takes
        // the turn up again; a shell left running (a server) does not count.
        if (event.background?.some((job) => job.kind !== "shell")) return
        if (input.agent_id) {
          // Asked again later, it starts again.
          await finish(sessionID)
          return
        }
        const { output } = await run("stop", { ...input, stop_hook_active: asked.has(sessionID) })
        if (output?.decision === "block" && !asked.has(sessionID)) {
          asked.add(sessionID)
          await ctx.session.synthetic({ sessionID, text: output.reason, description: "nomd: handoff" })
          return
        }
        working.delete(sessionID)
      }),
    )

    await ctx.shell.hook("create.before", (event) => {
      for (const name of INHERITED) event.env[name] = undefined
    })

    if (SHELL_RULES)
      await ctx.tool.hook(
        "execute.before",
        safely("shell", async (event) => {
          if (event.tool !== "shell" || typeof event.input?.command !== "string") return
          const input = await begin(event.sessionID)
          // The tool's description names the shell that will run it.
          const shell = /\busing ([\w-]+)/.exec(event.info?.description ?? "")?.[1]
          await hook("pre-tool-use", event.sessionID, {
            ...input,
            tool_name: "shell",
            tool_use_id: event.id,
            tool_input: { command: event.input.command, shell },
          })
        }),
      )

    // What an event ends, in the order the events came. One can come while
    // the session is still starting: only then is it known, and what it is.
    let ending = Promise.resolve()
    const end = (sessionID, deleted) => {
      const callback = safely("ending", async () => {
        await starting.get(sessionID)?.catch(() => {})
        // A turn begun meanwhile goes on.
        if (deleted || (known.get(sessionID)?.agent_id && !working.has(sessionID))) await finish(sessionID)
      })
      ending = ending.then(callback)
    }

    const events = new AbortController()
    const listen = safely("events", async () => {
      const types = ["session.execution.failed", "session.execution.interrupted", "session.deleted"]
      for await (const event of ctx.event.subscribe({ types, signal: events.signal })) {
        const sessionID = event.data?.sessionID
        if (!known.has(sessionID) && !starting.has(sessionID)) continue
        // One stopped by OpenCode's own end goes on when it is back.
        if (event.data.reason === "shutdown") continue
        // A turn that fails or is interrupted ends with no idle hook. Taken
        // off at once: the next message may come before the start is over.
        working.delete(sessionID)
        end(sessionID, event.type === "session.deleted")
      }
    })
    void listen()

    return async () => {
      events.abort()
      // One in the middle of a turn goes on in the next instance, which
      // takes it up; its claims stay.
      const idle = [...known.keys()].filter((id) => !known.get(id).agent_id && !working.has(id))
      await Promise.all(idle.map((id) => finish(id)))
    }
  },
}
