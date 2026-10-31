_ <- do
  let target = Ref.internalAgentRef 17 1
      input = Text.pack (show (Exts.noinline (41 :: Int) + 1))
  _ <- Agents.request @() target input Agents.defaultRequestOptions
  pure ()
