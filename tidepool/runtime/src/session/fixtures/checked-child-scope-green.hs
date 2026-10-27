do
  outcome <- Scope.withScope (\_ -> asyncSpawn (sleep (milliseconds 1)) >> pure ())
  case Scope.scopeBody outcome of
    Right () -> pure (41 :: Int)
    Left _ -> error "scope child failed"
