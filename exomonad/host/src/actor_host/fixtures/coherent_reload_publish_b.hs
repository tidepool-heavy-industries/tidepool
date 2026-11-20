do
  Right expectedA <- Files.readFile "reload-inputs/work-a.txt"
  Right workB <- Files.readFile "reload-inputs/work-b.txt"
  Right promptB <- Files.readFile "reload-inputs/prompt-b.txt"
  Right () <- Files.writeFile ".exomonad/Project/Work.hs" workB
  Right () <- Files.writeFile ".exomonad/prompts/agent.md" promptB
  reloadSource [] >>= \outcome -> case outcome of
    Right (ReloadRetirement receipt) -> case (reloadRetirementState receipt, reloadOperationalSettlement receipt) of
      (Just (ReloadBPublished changed _), ReloadOperationalSettled)
        | "Project.Work" `elem` changed && revisionIdentity (reloadPrevious receipt) /= revisionIdentity (reloadCandidate receipt) -> do
            Right (_, runningA) <- readSourceModule "Project.Work"
            display (aClosure 1 == 2 && Work.readStamp aToken == 7 && runningA == expectedA)
      _ -> error (tshow receipt)
    other -> error (tshow other)
