state <- pollResponse original
removed <- forgetResponse original
stale <- forgetResponse original
display $ case state of
  ResponseReady r -> responseValue r == 41 && removed == ResponseForgotten && stale == ResponseForgetRejected ReplyStale
  _ -> False
