reloadSource ["Project.ExtraCheck"] >>= \result -> case result of
  Right (ReloadRetirement receipt) -> case (reloadRetirementState receipt, reloadOperationalSettlement receipt) of
    (Just (ReloadBPublished changed _), ReloadOperationalSettled)
      | "Project.Work" `elem` changed && revisionIdentity (reloadPrevious receipt) /= revisionIdentity (reloadCandidate receipt) -> display True
    _ -> error (tshow receipt)
  Right other -> error (tshow other)
  Left failure -> error (tshow failure)
