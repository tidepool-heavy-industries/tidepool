reloadSource ["Project.ExtraCheck"] >>= \result -> case result of
  Right (ReloadPublished _ _ _ _) -> display True
  Right other -> error (tshow other)
  Left failure -> error (tshow failure)
