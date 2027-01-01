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

- Use `playwright screenshot "$url" page.png` or `playwright pdf "$url" page.pdf`.
  Both use the system headless Chromium. No browser download or display is needed.
- For interactive work, choose a unique session per task. Run
  `agent-browser --session "$session" open "$url"`, reuse that session for
  `snapshot -i` and actions, then run `agent-browser --session "$session" close`.
- In Node, load `const { chromium } = require('/usr/libexec/pioneer/playwright')`
  and use `await chromium.launch({ executablePath: '/usr/bin/chromium', chromiumSandbox: true })`.
  Close the browser in `finally`. Report sandbox failures and keep isolation enabled.
- Use CSS families `Inter`, `Geist` and `Geist Mono`. Check the full list with
  `jq '.fonts.families' /usr/share/pioneer-os/capabilities.json`.

## Files and resources

- Keep projects under `/var/lib/pioneer-workspaces`. Treat the agent home
  at `/var/lib/pioneer-agents` as shared. Avoid changing global tool settings.
- Use `mktemp -d` for short-lived scratch files. Keep large intermediates in
  the workspace. Gateway's private `/tmp` can disappear on service restart.
- Use the input and output paths supplied by Gateway. Treat `materialized`
  inputs as read-only and put deliverables in the assigned `output` directory.
  Keep credentials out of artifacts, logs and command arguments.
- Check free space on the target filesystem before large writes. Start with
  modest parallelism. After a memory kill, reduce workers. On a full disk,
  remove only your own disposable files and recheck available space.

## Execution and recovery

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
