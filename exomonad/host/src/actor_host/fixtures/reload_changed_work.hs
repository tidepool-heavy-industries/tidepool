reloadSource [] >>= \outcome -> case outcome of
  Right (ReloadRetirement receipt) -> case (reloadRetirementState receipt, reloadOperationalSettlement receipt) of
    (Just (ReloadBPublished changed _), ReloadOperationalSettled) ->
      display (saved == (1 :: Int) && changed == ["Project.Work"] && revisionIdentity (reloadPrevious receipt) /= revisionIdentity (reloadCandidate receipt))
    _ -> display False
  _ -> display False
