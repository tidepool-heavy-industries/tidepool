do
  observedResult <- do
    job <- Cmd.background
      (Cmd.withArguments [pack "DELAY"] (Cmd.bashCommand (pack "sleep \"$1\"")))
    let label = Just (pack "command-finished")
    ready <- Watch.watch label (Cmd.awaitFinished job)
    result <- Watch.await (Watch.observed ready)
    case result of
      Left failure -> error (tshow failure)
      Right _ -> pure True
  if observedResult then pure () else error "watch result changed"
