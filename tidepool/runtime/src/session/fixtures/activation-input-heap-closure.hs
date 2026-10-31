_ <- do
  let target = Ref.internalAgentRef 17 1
      input = Exts.noinline Just (\(n :: Int) -> n + Exts.noinline (41 :: Int))
  _ <- Agents.request @() target input Agents.defaultRequestOptions
  pure ()
