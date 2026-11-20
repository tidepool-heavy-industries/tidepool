reloadSource [] >>= \outcome -> case outcome of
  Right (ReloadRetirement receipt) -> case (reloadRetirementState receipt, reloadOperationalSettlement receipt) of
    (Just (ReloadBPublished changed _), ReloadOperationalSettled)
      | "Project.RecordingReloadProbe" `elem` changed && revisionIdentity (reloadPrevious receipt) /= revisionIdentity (reloadCandidate receipt) ->
          display ("published" :: String)
    _ -> display (show outcome)
  _ -> display (show outcome)
