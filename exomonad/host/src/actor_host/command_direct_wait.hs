import qualified Tidepool.Agent.Watch as W
job <- Cmd.start [bash|printf direct-wait|]
report <- W.await (Cmd.awaitFinished job)
capture <- Cmd.captureReport job
case report of { Right finished -> (Cmd.commandOutcome (Cmd.completionResult finished), fmap Cmd.sourceCommit (Cmd.completionSource finished), fmap Cmd.reportOutputComplete capture); Left issue -> error ("direct wait was unavailable: " <> T.pack (show issue)) }
"direct-wait-captured" :: Text
