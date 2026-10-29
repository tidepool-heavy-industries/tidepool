ancestorFinished <- Cmd.await ancestorJob
let ancestorResult = Cmd.commandResult ancestorFinished
display (Cmd.commandOutcome ancestorResult == Cmd.CommandExited 0
  && Cmd.commandCleanup ancestorResult == Cmd.CommandClean)
