do
  thread <- asyncSpawn (sleep (milliseconds 1) >> sleep (milliseconds 1))
  _ <- asyncJoinAny [thread]
  pure (41 :: Int)
