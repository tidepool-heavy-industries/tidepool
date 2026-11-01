import qualified Tidepool.Effects.Core as Effects
Right checkedStatus <- Files.sourceStatus
candidateSource <- readSourceModule "Project.BrokenProbe"
Right (_, retainedWork) <- readSourceModule "Project.Work"
Right expectedWork <- Files.readFile "reload-inputs/work-a.txt"
display (reloadSentinel == 73 && retainedWork == expectedWork
  && all (\source -> Effects.sourceModuleName source /= "Project.BrokenProbe")
       (Effects.revisionModules (Effects.statusActive checkedStatus))
  && any (\source -> Effects.sourceModuleName source == "Project.BrokenProbe")
       (Effects.revisionModules (Effects.statusDisk checkedStatus))
  && either (const True) (const False) candidateSource)
