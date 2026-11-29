// the text of the "Vim Cheat Sheet" command
pub const CHEAT_SHEET: &str = "\
Neutronium vim mode cheat sheet

Modes
  Esc, ctrl-[         back to normal mode
  i a I A o O gi gI   insert (before, after, line start, line end, line below, line above)
  R                   replace
  v V ctrl-v          visual, visual line, visual block
  :                   command line, / and ? search

Motions (all take a count)
  h j k l             left, down, up, right (gj gk follow soft wrapped rows)
  w W b B e E ge gE   words
  0 ^ $ g_ |          line start, first non blank, end, last non blank, column
  gg G {n}G           file start, end, line n
  f F t T ; ,         find a char on the line, repeat, reverse
  % { } ( )           matching bracket, paragraphs, sentences
  H M L               top, middle, bottom of the screen
  * # n N             word search, next, previous
  ma  `a  'a          set a mark, jump to it
  ctrl-o ctrl-i       jump list back and forward
  gd gD K             definition, declaration, hover
  gs{c}{c}{label}     jump label to a two char match on screen (also after an operator)

Operators (d c y > < = gu gU g~), with a motion, a count or a text object
  dd cc yy >> <<      the whole line
  D C Y               to the end of the line
  x X s S r{c}        delete char, substitute, replace char
  p P gp gP           paste (linewise or charwise)
  J gJ                join lines
  u ctrl-r .          undo, redo, repeat the last change
  ~ ctrl-a ctrl-x     toggle case, increment, decrement
  =                   format the range with the language server

Text objects (after an operator or in visual mode)
  iw aw iW aW         words
  is as ip ap         sentences, paragraphs
  i\" a\" i' a' i` a`   quotes
  i( a( ib  i[ a[  i{ a{ iB  i< a<   brackets
  it at               tags
  ia aa               arguments

Registers
  \"a-z \"A-Z           named, uppercase appends
  \"0 \"1-9 \"-          last yank, delete history, small delete
  \"+ \"*               system clipboard
  \"_ \". \": \"/         black hole, last insert, last command, last search

Macros
  q{reg} ... q        record, @{reg} play, @@ repeat, {n}@{reg}

Visual mode
  o O                 swap ends, gv reselect, I A insert or append on every block line
  d c y > < u U ~ J   operators on the selection, S{char} surrounds

Surround
  ys{motion}{char}    add, yss for the line
  cs{old}{new} ds{c}  change, delete
  chars: ( ) [ ] { } < > b B r a, quotes, t for a tag

Ex commands
  :w :q :wq :x :q! :wa :qa :e {file} :sp :vs :bn :bp :noh
  :{line}  ranges: % . $ 'a '< '> n,m +n /pat/
  :s/pat/rep/flags    flags g i c (confirm with y n a q l)
  :g/pat/cmd  :v/pat/cmd  :norm {keys}  :sort [u n i]
  :d :y :m :t :> :<  :j  :set ic scs wrap hls

Settings (config.toml)
  vim_mode = true
  vim_use_system_clipboard = false
  vim_timeout_ms = 300
  [vim]
  leader = \" \"
  imap = { \"jk\" = \"<esc>\" }
  nmap = { \"<leader>w\" = \":w<cr>\" }
  nnoremap = { \"<leader>s\" = \"<action>workspace::SplitRight\" }
";
