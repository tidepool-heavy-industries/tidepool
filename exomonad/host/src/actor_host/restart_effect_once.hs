import qualified Tidepool.Command as Cmd

_ <- do
  finished <- Cmd.run (Cmd.argv ["sh", "-c", "printf x >> restart-effect-executions"])
  let result = Cmd.commandResult finished
  if Cmd.commandOutcome result == Cmd.CommandExited 0 && Cmd.commandCleanup result == Cmd.CommandClean
    then display True
    else error ("restart effect command failed: " <> show result)
