brief :: Show a => Either I.QueryError a -> T.Text
brief = either (\e -> "LEFT " <> T.take 300 (T.pack (show e))) (T.take 400 . T.pack . show)

probes <- traverse (I.typeOfExpression Nothing)
  ["I.here \"square\"", "I.inModule \"Data.List\"", "I.typeSearch", "I.rowFit"]
display (map brief probes)
