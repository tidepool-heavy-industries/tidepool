do
  Right () <- Files.writeFile publicReplyEntered "waiting"
  Right publicReplyResult <- ReplyActors.await (ReplyActors.result publicReplyRequest)
  display publicReplyResult
