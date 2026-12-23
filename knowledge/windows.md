---
triggers: open, launch, start, run, switch*, go to, go back, back to, bring*, pull up, show me, focus, close, minimi*, maximi*, restore, window*, app, application, program, chrome, browser, tab, tabs
attach: open_windows
---
Opening and switching apps:
- <open_windows> lists the windows open right now: id, app, title, and whether it's focused or minimized. If the app the user names is already open, bring it forward with focus_window (id) instead of launching it again; that also restores a minimized window. Launch a new copy only if none is open or the user asks for a new window.
- Several windows of one app: choose by what the user said (page, document, profile, account) against the titles. If the titles don't settle it, focus the likeliest one and check the screenshot.
- focus_window returns a screenshot: check it before continuing.
