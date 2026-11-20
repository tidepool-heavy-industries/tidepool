do
  Right before <- sourceStatus
  reloadSource [] >>= \outcome -> do
    Right after <- sourceStatus
    case outcome of
      Right (ReloadRetirement receipt) -> case (reloadRetirementState receipt, reloadOperationalSettlement receipt) of
        (Just (ReloadBPublished changed _), ReloadOperationalSettled) ->
          display ("Project.Vibe" `elem` changed
            && revisionIdentity (statusActive after) == revisionIdentity (statusActive before)
            && revisionIdentity (reloadPrevious receipt) == revisionIdentity (statusActive before)
            && revisionIdentity (reloadCandidate receipt) /= revisionIdentity (statusActive before))
        _ -> display False
      _ -> display False
