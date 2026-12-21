stagedSeed <- StageEff.send (Print (StageText.pack "11")) >> pure (41 :: Int)
data StagedPlainMarker = StagedPlainMarker
stagedPlain <- StageEff.send (Print (StageText.pack "12")) >> pure (Carrier.carrierBaseline stagedSeed)
data StagedTextMarker = StagedTextMarker
stagedText <- StageEff.send (Print (StageText.pack "13")) >> pure (Carrier.lateCarrierTextLength "forty-one")
segmentRecordRendered (fst (StageDisplay.workbenchDisplay stagedText))
segmentRecord (stagedPlain + stagedText)
stagedText
