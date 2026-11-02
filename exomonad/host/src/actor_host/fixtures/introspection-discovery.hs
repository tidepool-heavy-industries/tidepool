display (case detail of
  Left _ -> False
  Right info -> case Introspection.identifierDeclaration info of
    Introspection.ValueDeclaration signature ->
      all (\piece -> T.isInfixOf piece (Introspection.typeCanonical signature)) ["forall", "Eff", "Request"]
    _ -> False)
context <- Introspection.info
  (Introspection.inNamespace Introspection.TypeName
    (Introspection.inModule "Tidepool.Actors.Exomonad" "SpawnContext"))
display (case context of
  Left _ -> False
  Right info ->
    let names = map (Introspection.identifierName . Introspection.constructorRef) (Introspection.constructors info)
    in all (`elem` names) ["ForkCtx", "FreshCtx"])
workspace <- Introspection.info
  (Introspection.inNamespace Introspection.TypeName
    (Introspection.inModule "Tidepool.Actors.Exomonad" "Workspace"))
display (case workspace of
  Left _ -> False
  Right info -> "SameDir" `elem` map (Introspection.identifierName . Introspection.constructorRef) (Introspection.constructors info))
model <- Introspection.typeOf (Introspection.here "currentModel")
display (case model of
  Left _ -> False
  Right info -> "Model" `T.isInfixOf` Introspection.typeCanonical (Introspection.typeExpression info))
