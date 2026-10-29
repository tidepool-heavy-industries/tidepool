import qualified Tidepool.Command as Cmd

_ <- do
  job <- Cmd.start (Cmd.argv
    [ "sh", "-c"
    , "printf ready > .exomonad/state/final-result-ready; while ! test -f .exomonad/state/final-result-release; do sleep 0.05; done"
    ])
  finished <- Cmd.await job
  let result = Cmd.commandResult finished
  if Cmd.commandOutcome result == Cmd.CommandExited 0 && Cmd.commandCleanup result == Cmd.CommandClean
    then display (40 + 2 :: Int)
    else error "final-result gate command did not finish cleanly"
