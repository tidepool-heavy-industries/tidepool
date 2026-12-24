(installer, replacement, changedInstaller) <- pure
  ( CapturedSpecInstaller.installer "retained notebook value"
  , CapturedSpecInstaller.installer "replacement notebook value"
  , CapturedSpecInstaller.changedInstaller "different notebook value"
  )
