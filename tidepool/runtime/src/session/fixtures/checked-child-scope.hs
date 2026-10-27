do
  outcome <- Scope.withScope (\_ -> do
    sleep (milliseconds 1)
    sleep (milliseconds 1)
    pure (41 :: Int))
  case Scope.scopeBody outcome of
    Right value -> pure value
    Left _ -> error "scope child failed"
