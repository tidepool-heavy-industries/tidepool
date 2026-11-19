rs <- pollResponse relayRun
rr <- pollResponse replayed
old <- forgetResponse original
releasedRelay <- forgetResponse relayRun
releasedReplay <- forgetResponse replayed
stopRelay <- stopAgent relay
stopWorker <- stopAgent sharedWorker
display $ case (rs, rr) of
  (ResponseReady r, ResponseReady w) ->
    responseValue r == 91 && responseValue w == 41
      && old == ResponseForgetRejected ReplyStale
      && releasedRelay == ResponseForgotten && releasedReplay == ResponseForgotten
      && stopRelay == StoppedNow && stopWorker == StoppedNow
  _ -> False
