import Tidepool.Actors.Exomonad

reviewAnswer <- await (settlement handleReview)
display (case reviewAnswer of { Right (Right answer) -> answer == "review-ready"; _ -> False })
