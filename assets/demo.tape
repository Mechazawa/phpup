Output assets/demo.gif

Set Shell "bash"
Set FontFamily "JetBrains Mono"
Set FontSize 15
Set Width 960
Set Height 600
Set Padding 22
Set Margin 14
Set MarginFill "#181825"
Set BorderRadius 10
Set WindowBar Colorful
Set Theme "Catppuccin Mocha"
Set TypingSpeed 40ms
Set Framerate 20

Hide
Type 'export REPO_DIR="$PWD"'
Enter
Type 'export HOME="${DEMO_HOME:-/tmp/phpup-demo/home}"'
Enter
Type 'export PHPUP_ROOT="$HOME/.phpup"'
Enter
Type 'mkdir -p "$HOME" && sh "$REPO_DIR/scripts/demo-setup.sh" "$HOME"'
Enter
Type 'eval "$(phpup init bash --auto --prompt)"'
Enter
Type "export PS1='\[\e[38;5;111m\]\W\[\e[0m\] \[\e[38;5;183m\]$(__phpup_prompt)\[\e[0m\] \[\e[38;5;114m\]❯\[\e[0m\] '"
Enter
Type 'cd "$HOME" && clear'
Enter
Sleep 400ms
Show

Type "phpup list"
Enter
Sleep 1.5s

Type "phpup info 8.4"
Enter
Sleep 2.0s

Type "clear"
Enter
Sleep 300ms

Type "cat app/composer.json"
Enter
Sleep 1.4s

Type "cd app/src"
Enter
Sleep 1.4s

Type "php -v"
Enter
Sleep 1.6s

Type "cd ~"
Enter
Sleep 1.4s

Type "phpup clean --all --dry-run"
Enter
Sleep 2.5s
