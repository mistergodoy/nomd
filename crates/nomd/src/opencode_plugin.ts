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

// Runs one of nomd's hooks: its output, or why it failed. Never rejects.
function run(event, input) {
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
    // Sessions compacted since their last step.
    const compacted = new Set()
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
      if (result.error) {
        console.error(`nomd: ${event}: ${result.error}`)
        return result
      }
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

    // Opens the session for nomd, once, and again after a compaction.
    const begin = async (sessionID) => {
      const compact = compacted.delete(sessionID)
      const before = known.get(sessionID)
      if (before && !compact) return before
      const input = before ?? (await place(sessionID))
      // Another call began it meanwhile (two of its subagents starting).
      if (!before && known.has(sessionID)) return known.get(sessionID)
      known.set(sessionID, input)
      if (input.agent_id) {
        if (!known.has(input.session_id)) await begin(input.session_id)
        await hook("subagent-start", sessionID, input)
        return input
      }
      let source = "compact"
      if (!compact) {
        if (forked.delete(sessionID)) source = "fork"
        else source = (await ctx.session.context({ sessionID })).length > 0 ? "resume" : "startup"
      }
      await hook("session-start", sessionID, { ...input, source })
      return input
    }

    // Ends a session, or a subagent, for nomd.
    const finish = async (sessionID) => {
      const input = known.get(sessionID)
      known.delete(sessionID)
      for (const kept of [pending, compacted, forked, asked, working]) kept.delete(sessionID)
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
        const input = await begin(event.sessionID)
        // What a subagent is asked is the agent's text, not the user's.
        if (input.agent_id) return
        const result = await hook("prompt", event.sessionID, { ...input, prompt: event.prompt?.text ?? "" })
        // OpenCode has no way to refuse the message: the failure goes with it.
        if (result.error)
          push(event.sessionID, {
            text: `nomd: this message goes without the project's memory. Tell the user, and do not take the memory for empty: ${result.error}`,
            description: "nomd failed on this message",
          })
      }),
    )

    await ctx.session.hook(
      "experimental.step",
      safely("step", async (event) => {
        if (compacted.has(event.sessionID)) await begin(event.sessionID)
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

    const events = new AbortController()
    const listen = safely("events", async () => {
      const types = ["session.compaction.ended", "session.deleted"]
      for await (const event of ctx.event.subscribe({ types, signal: events.signal })) {
        const sessionID = event.data?.sessionID
        if (!known.has(sessionID)) continue
        if (event.type === "session.compaction.ended") compacted.add(sessionID)
        else await finish(sessionID)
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
