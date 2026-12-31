# The animation in README. All data are invented, see demo.py:
#
#   cargo build --release && mkdir -p target/demo && python3 assets/demo.py target/demo/shop.log && vhs assets/demo.tape

Output assets/img.gif
Set Shell bash
Set FontFamily "Menlo"
Set FontSize 16
Set Width 1240
Set Height 720
Set Padding 14
Set Framerate 12
Set TypingSpeed 60ms
Set Theme { "name": "logutil", "black": "#1b1f27", "red": "#e5534b", "green": "#57ab5a", "yellow": "#daaa3f", "blue": "#56b6f0", "magenta": "#b083f0", "cyan": "#56b6f0", "white": "#d5d9e0", "brightBlack": "#7d8590", "brightRed": "#e5534b", "brightGreen": "#57ab5a", "brightYellow": "#daaa3f", "brightBlue": "#56b6f0", "brightMagenta": "#b083f0", "brightCyan": "#56b6f0", "brightWhite": "#ffffff", "background": "#14171d", "foreground": "#d5d9e0", "selection": "#214a6e", "cursor": "#56b6f0" }

Hide
Type "export COLORTERM=truecolor PS1='$ ' PATH=$PWD/target/release:$PATH && cd target/demo && (python3 ../../assets/demo.py shop.log --live & echo $! > live.pid) && clear"
Enter
Sleep 1s
Show

Type "logutil shop.log --count -1"
Sleep 400ms
Enter
Sleep 2.5s
Down@250ms 3
Sleep 600ms
Right
Sleep 1.5s

# requests by API key
Type "3"
Sleep 1s
Type "b"
Sleep 800ms
Type "apikey"
Sleep 600ms
Enter
Sleep 1.2s
Down@400ms 2
Sleep 1.5s

Type "5"
Sleep 2s
Type "6"
Sleep 2s
Type "7"
Sleep 2s

# a filter for all tabs
Type "F"
Sleep 400ms
Type "status >= 500"
Sleep 400ms
Enter
Sleep 700ms
Type "1"
Sleep 2.5s
Escape
Sleep 500ms

# one request with all its fields
Type "2"
Sleep 1s
Enter
Sleep 2.5s
Escape
Type "q"
Sleep 500ms

Type "logutil shop.log --show ips,apikey --top 5"
Sleep 300ms
Enter
Sleep 3.5s

Hide
Type "kill $(cat live.pid)"
Enter
