asyncSpawn (Scope.withScope (\_ -> Scope.withScope (\_ -> sleep (milliseconds 1))) >> pure ()) >> pure (41 :: Int)
