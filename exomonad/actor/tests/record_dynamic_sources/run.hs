do
  let { watcherSpec = R.definition "dynamic-source-watcher" (Actor.Selected (knownEffects @'[Actor]))
      (Watcher
        0
        (\target -> do
          own <- R.self @Watcher
          R.attach (watcherEvent own) (R.lifecycle target))
        (\() -> R.get)
        (\() -> pure ())
        (R.on mempty (\_ -> R.modify' (+ 1))))
    ; tools current = Tools
      { runCase = finishTool "Attach a lifecycle source to this actor." $ \_ -> do
          watcher <- R.start watcherSpec
          attached <- R.call (watcherBegin (R.client watcher)) watcher
          before <- R.call (watcherCount (R.client watcher)) ()
          observed <- R.call (watcherCount (R.client watcher)) ()
          finished <- R.finish watcher
          pure (CaseOutput (attached == Right () && before == 1 && observed == 1 && finished == Actor.Completed 1)
            (T.pack (show attached)) observed, current)
      }
    }
  serveToolsWith 0 tools
