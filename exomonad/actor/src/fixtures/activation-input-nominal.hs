_ <- do
  let target = Ref.internalAgentRef 17 1
      options = Agents.defaultRequestOptions { Agents.requestLabel = Just "nominal-input" }
      project (Nominal.Token (Nominal.Leaf n)) = n
  _ <- Agents.request @Nominal.Token target (Nominal.Token (Nominal.Leaf 37), project) options
  pure ()
