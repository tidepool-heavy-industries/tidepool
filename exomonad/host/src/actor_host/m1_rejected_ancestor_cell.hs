ancestorJob <- Cmd.background (Cmd.argv
  [ "sh", "-c"
  , "printf ready > ancestor-command-ready; while ! test -f ancestor-output-release; do sleep 0.05; done; printf 'once\\n' >> ancestor-command-effects; printf ancestor-command-complete"
  ])
display (40 + 2 :: Int)
