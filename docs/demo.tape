# docs/demo.tape — 12-second reproducible demo for faultvet README
# Run with: EXA_API_KEY="..." vhs docs/demo.tape

Output docs/demo.gif

Require faultvet
Require cat

Set Shell "bash"
Set FontFamily "JetBrains Mono"
Set FontSize 15
Set LineHeight 1.25
Set LetterSpacing 0
Set Width 920
Set Height 540
Set Padding 24
Set Margin 12
Set MarginFill "#090B0E"
Set BorderRadius 10
Set WindowBar Colorful
Set Framerate 30
Set TypingSpeed 24ms
Set CursorBlink false

# High-contrast monochrome forensic palette (vermilion fault + emerald verified)
Set Theme { "name": "FaultvetForensic", "black": "#0D0F12", "red": "#E5484D", "green": "#30A46C", "yellow": "#F5A524", "blue": "#5B9CF6", "magenta": "#A3A8B3", "cyan": "#7DD3FC", "white": "#E6E8EB", "brightBlack": "#5A6270", "brightRed": "#FF6369", "brightGreen": "#46C386", "brightYellow": "#F7B955", "brightBlue": "#7FB2FA", "brightMagenta": "#C4C9D4", "brightCyan": "#A5E3FD", "brightWhite": "#FFFFFF", "background": "#0D0F12", "foreground": "#E6E8EB", "selection": "#242A33", "cursor": "#E6E8EB" }

# Stage realistic colored stderr fixture (Next.js + lightningcss + local path + Bearer token)
Hide
Type "export PS1='\[\e[38;5;244m\]$\[\e[0m\] '"
Enter
Type "printf '%b' '\x1b[1m\x1b[31m ⨯\x1b[39m\x1b[22m Failed to compile.\n\x1b[90m2026-12-24T04:10:12.441Z\x1b[39m auth: Bearer eyJhbGciOiJIUzI1NiJ9.secretpayload\n\x1b[31mError: Cannot find module '\''../lightningcss.darwin-arm64.node'\''\x1b[39m\n- \x1b[90m/Users/andi.pratama/repos/secret-saas/node_modules/lightningcss/node/index.js\x1b[39m\n- \x1b[90m/Users/andi.pratama/repos/secret-saas/node_modules/next/dist/build/webpack/index.js\x1b[39m\n' > /tmp/fv-crash.log"
Enter
Type "clear"
Enter
Show

# Beat 1 (0.0s - 3.4s): Show raw colored stderr containing local path + Bearer token
Type "cat /tmp/fv-crash.log"
Enter
Sleep 2.8s

# Beat 2 (3.4s - 12.0s): Run faultvet -> strips ANSI, scrubs PII, returns Evidence Dossier
Type "faultvet diagnose < /tmp/fv-crash.log"
Enter
Sleep 7.5s

# Clean up temporary fixture silently
Hide
Type "rm -f /tmp/fv-crash.log"
Enter
