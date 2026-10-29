do
  let { watcherSpec = R.definition "dynamic-source-failing-watcher" (Actor.Selected (knownEffects @'[Actor]))
      (Watcher
        0
        (\target -> do
          own <- R.self @Watcher
          R.attach (watcherEvent own) (R.lifecycle target))
        (\() -> R.get)
        (\() -> P.error "intentional handler failure")
        (R.on mempty (\_ -> R.modify' (+ 1))))
    ; tools current = Tools
      { runCase = finishTool "Retire a failed handler with an attached source." $ \_ -> do
          watcher <- R.start watcherSpec
          attached <- R.call (watcherBegin (R.client watcher)) watcher
          before <- R.call (watcherCount (R.client watcher)) ()
          R.send (watcherFail (R.client watcher)) ()
          finished <- Actor.awaitExit (R.actorRef watcher)
          pure (CaseOutput (attached == Right () && before == 1 && case finished of { Actor.Failed _ -> True; _ -> False })
            (T.pack (show attached)) before, current)
      }
    }
  serveToolsWith 0 tools
