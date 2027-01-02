# Working on PioneerOS

PioneerOS is a headless Fedora bootc host. Read `/usr/lib/pioneer-os-version`
for the installed image version. These paths describe the host. Inside a
microVM, use the guest's own paths and tools.

## Start a task

- Use the working directory assigned to your task. Check `pwd` and read the
  project's instructions before editing. Other agents may share the checkout.
  Preserve unrelated changes and check for concurrent edits before writing.
- Check tools with `command -v` in the shell that will run the work. Use
  project lockfiles and local environments for dependencies. If a tool is
  missing, use an available task runtime or report the missing prerequisite.
- Choose noninteractive commands with bounded waits. No local operator is
  watching for password prompts, desktop dialogs or browser sign-ins.

## Use the host tools

- Look up a command with `jq '.tools["rg"]' /usr/share/pioneer-os/capabilities.json`.
  The inventory describes the image. Check task permissions separately.
- For Python, use the project's environment or create a local `.venv` with
  `uv venv --python /usr/bin/python3`. System Python includes Pillow and PyYAML.
- Use the project's lockfile and package manager. For a pnpm project, start
  with `pnpm install --frozen-lockfile`. Keep dependencies local. Avoid global
  installs and changes to the shared shell profile or default Node version.
- For document conversion use `libreoffice --headless` with a per-task profile
  (`-env:UserInstallation=file://$(mktemp -d)`) to avoid sharing a running
  instance. Check `ffmpeg -encoders` before choosing a media output format.

## Browse and render

Use `agent-browser` first for browser tasks. Load Pioneer Browser if available
for this turn.

- **Native Pioneer** — find `pioneer/browser` in Skills. Call `read_skill`
  with its exact `skill:<id>` as `skill_id`. Resolve references under the
  returned `skill_asset_root`.
- **CLI and ACP** — use `pioneer-system-browser` through the runtime's skill
  mechanism. For explicit selections, apply the Codex or OpenCode skill
  input, invoke Claude's `Skill`, or read the exact `SKILL.md` path supplied
  by ACP. For file exports, read the current path and resolve references
  relative to its directory.

If the skill is absent, use permitted tools directly. Never guess a path
or reuse a previous turn's selection. Choose one unique session per task,
pass the same `--session` on every command and close only that session.

- The installed `agent-browser` launches system Chromium with its sandbox
  enabled. Skip installation. Report launch failures and access denials.
- Capture the current page with `agent-browser --session "$session" screenshot page.png`
  or `agent-browser --session "$session" pdf page.pdf` using the same session.
- Only use Playwright or direct Chromium control for an operation that
  `agent-browser` cannot perform. If needed, load Playwright in Node with
  `const { chromium } = require('/usr/libexec/pioneer/playwright')` and use
  `await chromium.launch({ executablePath: '/usr/bin/chromium', chromiumSandbox: true })`.
  Close the browser in `finally`.
- Use CSS families `Inter`, `Geist` and `Geist Mono`. Check the full list with
  `jq '.fonts.families' /usr/share/pioneer-os/capabilities.json`.

## Files and storage

- Keep working files under `/var/lib/pioneer-workdir`. Treat the agent home
  at `/var/lib/pioneer-home` as shared. Avoid changing global tool settings.
- Use `mktemp -d` for short-lived scratch files. Remove your temporary directory
  once all processes using it have finished, including background jobs. Keep
  large intermediates in the working directory. Gateway's private `/tmp` can
  disappear on service restart.
- Use the input and output paths supplied by Gateway. Treat `materialized`
  inputs as read-only and put deliverables in the assigned `output` directory.
  Keep credentials out of artifacts, logs and command arguments.
- Before large writes, read `available_bytes` in `/run/pioneer-storage/status.json`
  or `storage.available_bytes` from `pioneer_os_doctor`. The working
  directory, home, app data, and artifacts share a limit. Moving data between
  them does not free space. The OS budgets 5 GiB for services. The counters
  refresh every 30 seconds. Handle a failed write even after checking them.
  Gateway's temporary filesystem is separate and capped at 10% of RAM.
  On a full disk, remove only your own disposable files and recheck space.

## Check live resources

Call `pioneer_os_doctor` with `{"section":"resources"}` for current RAM, swap,
CPU, I/O, shared disk quota and your thread's process limits. This request
skips DNS and service probes. Omit `full`.

Gateway shares spare memory among active threads and services, then among
their processes. Limits change as work starts and finishes. Start with
modest parallelism. If a command runs out of memory, check the current
limits and reduce the worker count before retrying.

## Run long commands

- In native Pioneer, use `exec_command` with `tty` set to `true` to start a
  session. For example, `{"command":["cargo","build"],"tty":true,"yield_time_ms":1000}`
  waits up to a second for the first result. CLI and ACP agents should use
  their runtime's session controls.
- If Pioneer returns a session ID, pass it to `write_stdin` as `session_id`
  with `chars` set to `""` to read new output without sending input. Use
  `yield_time_ms` to wait between updates. Check the exit code before
  reporting success.
- If you lose the session, check whether the process is still running and
  inspect its logs and output files before starting another copy.

## Execution and recovery

- For host diagnostics, call `pioneer_os_doctor` with `{}` through Gateway.
  The agent shell can report false failures because its sandbox restricts
  access to devices such as `/dev/kvm`. Read the status, checks and remedies.
  When Gateway is installed, Doctor checks its HTTP health and readiness
  and reports Nono and Microsandbox SDK checks from the current startup.
  Both modes resolve `example.com` and make no repairs.
- Use `{"full": true}` only when deeper checks are needed and permitted.
  This writes temporary files, exercises installed tools, checks local pages with
  agent-browser and Playwright in Chromium and starts a disposable 512 MiB microVM.
- Outside Gateway, operators can run `pioneer-os-doctor --json` as `pioneer`
  and add `--full` for the same extended checks. Exit codes 0, 1 and 2 mean
  `ready`, `degraded` and `blocked`, respectively.
- Native commands run under Nono and Landlock, including in Full Access mode.
  Task permissions can narrow access further. On denial, check the resolved
  path and task permissions. Leave host packages, security policy and system
  services to the OS.
- Gateway manages Microsandbox for Apps and Workflow Code. Use the provided
  tools to run guests. Leave runtime paths and KVM access to Gateway. An
  uncached guest image can still require network access.
- Track processes and ports you start. Bind temporary previews to loopback
  unless the task requires wider access. Stop only your own processes.
- After a timeout or restart, inspect the result before repeating a write,
  submission or deployment. If blocked, report the failed step, the sanitized
  error and what completed so another agent can resume safely.
