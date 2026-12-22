import qualified Tidepool.Effects.Authored as Files
let publicAwaitThenFail jobKey entered completed = do
      job <- Cmd.lookupJob jobKey
      Right () <- Files.writeFile entered "waiting"
      result <- Cmd.await job
      let terminal = Cmd.commandResult result
      Right () <- Files.writeFile completed
        (if Cmd.commandOutcome terminal == Cmd.CommandExited 0 && Cmd.commandCleanup terminal == Cmd.CommandClean
           then "awaited-clean" else "unexpected-result")
      display (error "public-protocol-after-await" :: Int)
