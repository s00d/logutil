# The pictures in the documentation, all of invented data:
#
#   cargo build --release && mkdir -p target/demo/logs && python3 assets/demo.py target/demo/logs/shop.log --tab && vhs assets/shots.tape && sh assets/shots.sh
#
# picker.png shows the path of the folder: it is taken from a disk image mounted at /Volumes/logs.

Output target/demo/shots.gif
Set Shell bash
Set FontFamily "Menlo"
Set FontSize 22
Set Width 1720
Set Height 960
Set Padding 18
Set Framerate 5
Set Theme { "name": "logutil", "black": "#1b1f27", "red": "#e5534b", "green": "#57ab5a", "yellow": "#daaa3f", "blue": "#56b6f0", "magenta": "#b083f0", "cyan": "#56b6f0", "white": "#d5d9e0", "brightBlack": "#7d8590", "brightRed": "#e5534b", "brightGreen": "#57ab5a", "brightYellow": "#daaa3f", "brightBlue": "#56b6f0", "brightMagenta": "#b083f0", "brightCyan": "#56b6f0", "brightWhite": "#ffffff", "background": "#14171d", "foreground": "#d5d9e0", "selection": "#214a6e", "cursor": "#56b6f0" }

Hide
Type "export COLORTERM=truecolor PS1='$ ' PATH=$PWD/target/release:$PATH && cd target/demo/logs && clear && logutil"
Enter
Sleep 1.5s
Show
Sleep 700ms
Down 2
Sleep 1s
Screenshot target/demo/picker.png
Sleep 400ms
Hide
Escape
Sleep 300ms
Ctrl+C
Sleep 300ms
Type "clear; logutil shop.log --count -1"
Enter
Sleep 2.5s
Show
Sleep 700ms
Screenshot target/demo/overview.png
Sleep 400ms
Type "2"
Sleep 700ms
Screenshot target/demo/requests.png
Sleep 400ms
Type "3"
Sleep 700ms
Screenshot target/demo/clients.png
Sleep 400ms
Type "4"
Sleep 700ms
Screenshot target/demo/timeline.png
Sleep 400ms
Type "5"
Sleep 700ms
Screenshot target/demo/heatmap.png
Sleep 400ms
Type "6"
Sleep 700ms
Screenshot target/demo/security.png
Sleep 400ms
Type "7"
Sleep 700ms
Screenshot target/demo/performance.png
Sleep 400ms
Type "8"
Sleep 700ms
Screenshot target/demo/errors.png
Sleep 400ms
Type "9"
Sleep 700ms
Screenshot target/demo/bots.png
Sleep 400ms
Type "t"
Sleep 700ms
Down
Sleep 700ms
Screenshot target/demo/fields.png
Sleep 400ms
Type "t"
Sleep 700ms
Screenshot target/demo/own-tab.png
Sleep 400ms
Type "2"
Sleep 500ms
Enter
Sleep 700ms
Screenshot target/demo/record.png
Sleep 400ms
Escape
Sleep 300ms
Type "3"
Sleep 500ms
Type "b"
Sleep 700ms
Screenshot target/demo/group.png
Sleep 400ms
Type "apikey"
Sleep 400ms
Enter
Sleep 600ms
Down 2
Sleep 700ms
Screenshot target/demo/apikey.png
Sleep 400ms
Type "1"
Sleep 300ms
Type "F"
Sleep 200ms
Type "status >= 500"
Sleep 300ms
Enter
Sleep 700ms
Screenshot target/demo/filter.png
Sleep 400ms
Escape
Sleep 400ms
Type "q"
Sleep 500ms
Type "clear; logutil queries.log --count -1"
Enter
Sleep 1.5s
Type "4"
Sleep 700ms
Screenshot target/demo/queries.png
Sleep 400ms
Type "q"
Sleep 500ms
Type "clear"
Enter
Sleep 300ms
Type "logutil shop.log --show ips,apikey,bots --top 5"
Enter
Sleep 1.5s
Sleep 700ms
Screenshot target/demo/console.png
Sleep 400ms
Type "clear"
Enter
Sleep 300ms
Type "logutil shop.log -f --filter 'status >= 500' --count 5000"
Enter
Sleep 1.5s
Sleep 700ms
Screenshot target/demo/follow.png
Sleep 400ms
Ctrl+C
