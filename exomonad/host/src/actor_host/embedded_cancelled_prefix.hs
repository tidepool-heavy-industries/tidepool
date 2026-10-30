job <- Cmd.background [bash|printf cancellation-prefix|]
report <- await (Cmd.awaitFinished job)
fmap Cmd.completionSource report
sleep (seconds 30)
("unreachable suffix" :: Text)
