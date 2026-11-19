import qualified Tidepool.Effects.Authored as Files
do
  Right workB <- Files.readFile "reload-inputs/work-b.txt"
  Right promptB <- Files.readFile "reload-inputs/prompt-b.txt"
  Right extraB <- Files.readFile "reload-inputs/extra-b.txt"
  Right () <- Files.writeFile ".exomonad/Project/Work.hs" workB
  Right () <- Files.writeFile ".exomonad/prompts/agent.md" promptB
  Right () <- Files.writeFile ".exomonad/Project/ExtraCheck.hs" extraB
  Right stagedExtra <- Files.readFile ".exomonad/Project/ExtraCheck.hs"
  display (stagedExtra == extraB)
