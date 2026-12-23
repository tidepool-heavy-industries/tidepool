importedToken <- case recipientLeaf of
  Helper.Leaf n ->
    if snd sessionInput (fst sessionInput) + n == 42
      then pure (fst sessionInput)
      else error "recipient and sender values did not compose"
