import qualified Tidepool.Effects.Authored as Files
import qualified Data.Text as DiagnosticText

Right workB <- Files.readFile "reload-inputs/work-b.txt"
Right promptB <- Files.readFile "reload-inputs/prompt-b.txt"
Right () <- Files.writeFile ".exomonad/Project/Work.hs" workB
Right () <- Files.writeFile ".exomonad/prompts/agent.md" promptB
reloadSource [] >>= \outcome -> case outcome of
  Right (ReloadRetirement receipt) -> case (reloadRetirementState receipt, reloadOperationalSettlement receipt) of
    (Just (ReloadBPublished changed _), ReloadOperationalSettled)
      | "Project.Work" `elem` changed && revisionIdentity (reloadPrevious receipt) /= revisionIdentity (reloadCandidate receipt) ->
          display (aClosure 1 == 2 && Work.readStamp aToken == 7)
    _ -> error (DiagnosticText.pack (show receipt))
  other -> error (DiagnosticText.pack (show other))
