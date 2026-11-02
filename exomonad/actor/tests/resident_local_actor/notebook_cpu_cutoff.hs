{-# NOINLINE cpuSpin #-}
cpuSpin :: Int -> Int
cpuSpin n
  | n < 0 = n
  | otherwise = cpuSpin (if n == maxBound then 0 else n + 1)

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
cpuRunaway <- pure (cpuSpin cpuPrefix)
cpuRunaway `seq` pure ()
