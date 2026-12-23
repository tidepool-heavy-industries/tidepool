tokenResult <-
  if snd sessionInput importedToken == 37
    then pure (42 :: Int)
    else error "published token lost its original projection"
