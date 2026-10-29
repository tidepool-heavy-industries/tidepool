let terminalRequest (input :: Int) = do
      admitted <- request @Int nativeAgent input defaultRequestOptions
      pending <- case admitted of
        Left _ -> error "original request admission refused"
        Right request -> pure request
      retained <- retainRequest pending ActorOwned
      case retained of
        Left _ -> error "original request retention refused"
        Right () -> pure pending
response <- terminalRequest (10 :: Int)
pure True
