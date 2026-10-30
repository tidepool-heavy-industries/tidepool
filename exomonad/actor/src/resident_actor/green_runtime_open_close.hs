_ <- do
  opened <- send (Core.FormOpenWith (toJSON ("non-json" :: Text)))
  lease <- case opened of
    Right value -> pure value
    Left _ -> Core.error "controlled form open failed"
  closed <- send (Core.FormCloseWith lease)
  say (tshow (case closed of
    Right () -> True
    Left _ -> False))
