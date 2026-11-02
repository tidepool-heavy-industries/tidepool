{-# LANGUAGE BangPatterns #-}
cpuUnpublished :: Int
cpuUnpublished = 7

cpuPrefix <- pure x
x <- do
  job <- Cmd.background
    (Cmd.withArguments [pack "MARKER"] (Cmd.bashCommand (pack "true")))
  ready <- Watch.watch (Just (pack "cpu-prefix-finished")) (Cmd.awaitFinished job)
  result <- Watch.await (Watch.observed ready)
  case result of
    Left failure -> error (tshow failure)
    Right _ -> pure (11 :: Int)
cpuRunaway <- pure (
  let go !remaining !total
        | remaining <= 0 = total
        | otherwise = go (remaining - 1) (total + remaining)
  in go (maxBound - cpuPrefix) (0 :: Int))
cpuRunaway `seq` pure ()
